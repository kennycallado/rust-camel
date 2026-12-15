//! Clock and timer primitives that exist on every compilation target.
//!
//! Native targets, and WASI targets (`wasm32-wasip1`/`wasm32-wasip2`), re-export
//! the standard library and Tokio items unchanged, so behaviour there is
//! identical to calling them directly. Only the JavaScript backend
//! (`wasm32-unknown-unknown`, selected with `target_os = "unknown"`) needs
//! substitutes: there the standard `Instant::now`/`SystemTime::now` panic and
//! Tokio timers need a runtime driver, so this module uses `web-time` (JS
//! `performance.now`/`Date.now`) for the clocks and `gloo-timers` (JS
//! `setTimeout`) for sleeping. Use it at any site on the route compile or
//! exchange path that reads a clock or sleeps.
//!
//! Hosts such as Cloudflare Workers advance `Date.now()` and
//! `performance.now()` only on I/O, so a measured elapsed time can read zero
//! across pure CPU work. For that reason sleeping is NOT built on clock
//! arithmetic: a timer that re-checks the frozen clock never fires while the
//! caller waits on a subrequest (observed with `wasmtimer`), whereas a plain
//! `setTimeout` does. Resolution is host-provided: the JS monotonic clock
//! reads `performance.now()` and the JS wall clock reads `Date.now()` (both
//! millisecond-granular), native and WASI follow the platform, and hosts may
//! coarsen these clocks.
//!
//! # Parity with Tokio on the JavaScript backend
//!
//! - `sleep(Duration::ZERO)` is ready at once, like Tokio's.
//! - `setTimeout` takes a 32-bit signed delay and fires immediately for
//!   anything larger; longer sleeps are split into chunks so a huge duration
//!   waits instead of firing early (`Duration::MAX` never completes).
//! - `timeout` polls the future before the timer, so an already-ready future
//!   wins against a zero deadline, as with Tokio.
//! - Dropping a `sleep` (and so a `timeout`) clears its JS timer.
//!
//! # Verification boundary
//!
//! The following JavaScript-host behaviours are UNVERIFIED without a JS host:
//! `setTimeout` firing, drop-to-`clearTimeout` cancellation, zero-duration/timeout
//! parity, and `performance.now` monotonicity.

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use std::time::{Instant, SystemTime, UNIX_EPOCH};
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use tokio::time::error::Elapsed;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use tokio::time::{sleep, timeout};

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use web_time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub use self::wasm::{Elapsed, sleep, timeout};

/// Returns the current monotonic clock reading.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn now() -> Instant {
    Instant::now()
}

/// Returns the current monotonic clock reading.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn now() -> Instant {
    web_time::Instant::now()
}

/// Returns the current wall-clock time.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub fn wall_now() -> SystemTime {
    SystemTime::now()
}

/// Returns the current wall-clock time.
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn wall_now() -> SystemTime {
    web_time::SystemTime::now()
}

/// Longest delay `setTimeout` honours: its argument is a signed 32-bit
/// millisecond count, and larger values fire immediately.
#[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
const MAX_TIMER_CHUNK: std::time::Duration = std::time::Duration::from_millis(i32::MAX as u64);

/// Split `duration` into pieces `setTimeout` can wait for. A zero duration
/// yields none. `setTimeout` works in whole milliseconds and truncating would
/// make a sub-millisecond sleep return at once, so the final piece is rounded
/// up to the next millisecond, as Tokio rounds its deadlines up: the pieces sum
/// to `duration` or to less than one millisecond more.
#[cfg(any(test, all(target_arch = "wasm32", target_os = "unknown")))]
fn timer_chunks(duration: std::time::Duration) -> impl Iterator<Item = std::time::Duration> {
    let mut remaining = duration;
    std::iter::from_fn(move || {
        if remaining.is_zero() {
            return None;
        }
        let chunk = remaining.min(MAX_TIMER_CHUNK);
        remaining -= chunk;
        if !chunk.subsec_nanos().is_multiple_of(1_000_000) {
            let whole_ms = u64::try_from(chunk.as_millis()).unwrap_or(u64::MAX);
            return Some(std::time::Duration::from_millis(whole_ms + 1));
        }
        Some(chunk)
    })
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod wasm {
    use std::fmt;
    use std::future::Future;
    use std::time::Duration;

    use futures::future::{self, Either};

    use super::timer_chunks;

    /// A [`timeout`] elapsed before its future completed.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Elapsed(());

    impl fmt::Display for Elapsed {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("deadline has elapsed")
        }
    }

    impl std::error::Error for Elapsed {}

    /// The JS timer future is `!Send`. It lives in a local task; this side only
    /// awaits a channel receiver, so the returned future is `Send` without any
    /// `unsafe` wrapper. Dropping the sleep cancels the local task and the
    /// timer.
    pub async fn sleep(duration: Duration) {
        if duration.is_zero() {
            return;
        }
        let (mut tx, rx) = futures::channel::oneshot::channel::<()>();
        wasm_bindgen_futures::spawn_local(async move {
            let completed = {
                let cancelled = tx.cancellation();
                futures::pin_mut!(cancelled);
                let mut completed = true;
                for chunk in timer_chunks(duration) {
                    let timer = gloo_timers::future::sleep(chunk);
                    futures::pin_mut!(timer);
                    if let Either::Right(_) = future::select(timer, cancelled.as_mut()).await {
                        completed = false;
                        break;
                    }
                }
                completed
            };
            if completed {
                let _ = tx.send(());
            }
        });
        let _ = rx.await;
    }

    /// Polls `future` first, then the deadline, like Tokio's `timeout`.
    pub async fn timeout<F: Future>(duration: Duration, future: F) -> Result<F::Output, Elapsed> {
        futures::pin_mut!(future);
        match future::select(future, Box::pin(sleep(duration))).await {
            Either::Left((output, _)) => Ok(output),
            Either::Right(((), _)) => Err(Elapsed(())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::task::Poll;
    use std::time::Duration;

    use super::{MAX_TIMER_CHUNK, timer_chunks};

    #[test]
    fn zero_duration_has_no_chunks() {
        assert_eq!(timer_chunks(Duration::ZERO).count(), 0);
    }

    #[test]
    fn short_durations_are_one_chunk() {
        let d = Duration::from_millis(1500);
        assert_eq!(timer_chunks(d).collect::<Vec<_>>(), vec![d]);
        assert_eq!(
            timer_chunks(MAX_TIMER_CHUNK).collect::<Vec<_>>(),
            vec![MAX_TIMER_CHUNK]
        );
    }

    #[test]
    fn long_durations_are_split_without_loss_and_no_chunk_overflows() {
        let d = MAX_TIMER_CHUNK * 3 + Duration::from_millis(7);
        let chunks: Vec<_> = timer_chunks(d).collect();
        assert_eq!(chunks.len(), 4);
        assert!(chunks.iter().all(|c| *c <= MAX_TIMER_CHUNK));
        assert_eq!(chunks.iter().sum::<Duration>(), d);
    }

    #[test]
    fn sub_millisecond_remainders_round_up_not_to_zero() {
        let d = Duration::from_micros(400);
        assert_eq!(
            timer_chunks(d).collect::<Vec<_>>(),
            vec![Duration::from_millis(1)]
        );
        let d = Duration::from_micros(2_300);
        assert_eq!(
            timer_chunks(d).collect::<Vec<_>>(),
            vec![Duration::from_millis(3)]
        );
    }

    #[test]
    fn the_longest_duration_terminates_in_bounded_chunks() {
        // Lazily: the iterator never materialises ~10^11 chunks up front.
        let first: Vec<_> = timer_chunks(Duration::MAX).take(3).collect();
        assert_eq!(first, vec![MAX_TIMER_CHUNK; 3]);
    }

    #[test]
    fn i32_max_plus_submillis_rounds_up_to_next_millisecond_chunk() {
        let chunks = timer_chunks(MAX_TIMER_CHUNK + Duration::from_micros(400)).collect::<Vec<_>>();
        assert_eq!(chunks, vec![MAX_TIMER_CHUNK, Duration::from_millis(1)]);
    }

    #[tokio::test(start_paused = true)]
    async fn zero_duration_sleep_completes_without_waiting() {
        let before = tokio::time::Instant::now();
        crate::clock::sleep(Duration::ZERO).await;
        let after = tokio::time::Instant::now();
        assert_eq!(
            after.duration_since(before),
            Duration::ZERO,
            "zero-duration sleep must not advance the paused clock"
        );
    }

    #[tokio::test(start_paused = true)]
    #[allow(clippy::redundant_async_block)] // prescribed P2 shape: async block wrapping rx
    async fn timeout_prefers_ready_future_when_both_ready() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let fut = crate::clock::timeout(Duration::from_millis(1), async move { rx.await });
        tokio::pin!(fut);

        let first_poll_was_pending =
            std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx).is_pending())).await;
        assert!(first_poll_was_pending, "the timeout must start pending");

        tx.send(())
            .expect("the receiver is awaited by the timeout future");
        tokio::time::advance(Duration::from_millis(1)).await;

        let result = std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await;
        assert!(
            matches!(result, Poll::Ready(Ok(Ok(())))),
            "future-first must win when both sides are ready, got {result:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn zero_deadline_timeout_passthrough() {
        let result = crate::clock::timeout(Duration::ZERO, async { 42u8 }).await;
        assert_eq!(result, Ok(42u8));
    }

    #[tokio::test(start_paused = true)]
    async fn dropped_pending_timer_delivers_no_expiry_signal() {
        use tokio::sync::oneshot::error::TryRecvError;

        let (tx_keep, mut rx_keep) = tokio::sync::oneshot::channel::<&'static str>();
        let (tx_drop, mut rx_drop) = tokio::sync::oneshot::channel::<&'static str>();
        let mut keep = Box::pin(async move {
            crate::clock::sleep(Duration::from_secs(10)).await;
            let _ = tx_keep.send("fired");
        });
        let mut drop_me = Box::pin(async move {
            crate::clock::sleep(Duration::from_secs(10)).await;
            let _ = tx_drop.send("fired");
        });

        let keep_pending =
            std::future::poll_fn(|cx| Poll::Ready(keep.as_mut().poll(cx).is_pending())).await;
        let drop_pending =
            std::future::poll_fn(|cx| Poll::Ready(drop_me.as_mut().poll(cx).is_pending())).await;
        assert!(keep_pending, "the positive control must start pending");
        assert!(drop_pending, "the negative control must start pending");

        drop(drop_me);
        tokio::time::advance(Duration::from_secs(10)).await;

        let result = std::future::poll_fn(|cx| Poll::Ready(keep.as_mut().poll(cx))).await;
        assert!(
            matches!(result, Poll::Ready(())),
            "the positive control must fire after the advance, got {result:?}"
        );
        assert_eq!(rx_keep.try_recv(), Ok("fired"));
        assert_eq!(rx_drop.try_recv(), Err(TryRecvError::Closed));
    }

    #[tokio::test(start_paused = true)]
    async fn native_round_trip_of_each_free_function() {
        let before: crate::clock::Instant = crate::clock::now();
        let mut sleeper = Box::pin(crate::clock::sleep(Duration::from_millis(1)));
        let sleep_pending =
            std::future::poll_fn(|cx| Poll::Ready(sleeper.as_mut().poll(cx).is_pending())).await;
        assert!(sleep_pending, "the 1 ms sleep must start pending");
        tokio::time::advance(Duration::from_millis(1)).await;
        let sleep_result = std::future::poll_fn(|cx| Poll::Ready(sleeper.as_mut().poll(cx))).await;
        assert!(
            matches!(sleep_result, Poll::Ready(())),
            "the sleep must fire on the first poll after the advance, got {sleep_result:?}"
        );
        let after: crate::clock::Instant = crate::clock::now();
        assert!(after >= before, "the monotonic clock must not go backwards");

        let wall: crate::clock::SystemTime = crate::clock::wall_now();
        let since_epoch = wall
            .duration_since(crate::clock::UNIX_EPOCH)
            .expect("the wall clock must be after the Unix epoch");
        assert!(since_epoch.as_secs() > 1_000_000_000);

        let mut deadline = Box::pin(crate::clock::timeout(
            Duration::from_millis(1),
            crate::clock::sleep(Duration::from_secs(3600)),
        ));
        let deadline_pending =
            std::future::poll_fn(|cx| Poll::Ready(deadline.as_mut().poll(cx).is_pending())).await;
        assert!(deadline_pending, "the 1 ms timeout must start pending");
        tokio::time::advance(Duration::from_millis(1)).await;
        let timeout_result =
            std::future::poll_fn(|cx| Poll::Ready(deadline.as_mut().poll(cx))).await;
        assert!(
            matches!(timeout_result, Poll::Ready(Err(_))),
            "the timeout must expire on the first poll after the advance, got {timeout_result:?}"
        );

        let r: Result<u8, crate::clock::Elapsed> =
            crate::clock::timeout(Duration::ZERO, async { 1u8 }).await;
        assert_eq!(r, Ok(1u8));
    }

    #[tokio::test(start_paused = true)]
    async fn crate_root_reexports_resolve() {
        use crate::clock::{Instant, SystemTime, UNIX_EPOCH};

        let _: Instant = crate::now();
        let _: SystemTime = crate::wall_now();
        assert!(SystemTime::now().duration_since(UNIX_EPOCH).is_ok());
        let r: Result<u8, crate::Elapsed> = crate::timeout(Duration::ZERO, async { 1u8 }).await;
        assert_eq!(r, Ok(1u8));
        crate::sleep(Duration::ZERO).await;
    }
}
