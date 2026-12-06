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
//! `setTimeout` does.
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
}
