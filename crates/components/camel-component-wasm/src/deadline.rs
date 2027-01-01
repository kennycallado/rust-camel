//! invocation deadline helpers — one instant per invocation drives enforcement and the `camel_poll` clamp

use std::task::Poll;

/// Absolute invocation deadline for a `timeout_secs` budget, anchored at
/// invocation start ("now").
pub(crate) fn invocation_deadline(timeout_secs: u64) -> tokio::time::Instant {
    tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs)
}

/// Bound `fut` by an absolute clock deadline: once the clock crosses
/// `deadline`, fail with `timeout_error` instead of polling `fut` again.
///
/// NOT `tokio::time::timeout_at` (it polls the inner future first) and not a
/// biased `select!` alone (a ready timer is not clock expiry — tokio rounds
/// timer deadlines up to a millisecond tick, so a `Sleep` can still be
/// pending after the deadline). On EVERY poll: clock check → poll `fut` →
/// poll the timer only to register its waker. A timer ready before the
/// deadline is re-armed with `reset(deadline)` and the task self-wakes,
/// because a fired `Sleep` holds no waker (`Pending` without the self-wake
/// strands the task).
pub(crate) async fn with_invoke_deadline_at<F, T, E>(
    deadline: tokio::time::Instant,
    timeout_error: E,
    fut: F,
) -> Result<T, E>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    with_invoke_deadline_timer(
        deadline,
        tokio::time::sleep_until(deadline),
        timeout_error,
        fut,
    )
    .await
}

/// [`with_invoke_deadline_at`] with an injected timer. The `timer` parameter
/// is the test seam: tests pass a timer that fires before `deadline` (tokio
/// rounds timer deadlines up, so a real `sleep_until(deadline)` can never
/// deterministically report ready before the clock crosses `deadline`).
async fn with_invoke_deadline_timer<F, T, E>(
    deadline: tokio::time::Instant,
    timer: tokio::time::Sleep,
    timeout_error: E,
    fut: F,
) -> Result<T, E>
where
    F: std::future::Future<Output = Result<T, E>>,
{
    let mut fut = std::pin::pin!(fut);
    let mut timer = std::pin::pin!(timer);
    let mut timeout_error = Some(timeout_error);
    std::future::poll_fn(move |cx| {
        // 1. The clock is the authoritative expiry check — BEFORE polling
        //    `fut`, so an expired budget never reaches the inner future.
        if tokio::time::Instant::now() >= deadline {
            return Poll::Ready(Err(
                timeout_error.take().expect("timeout error taken once"), // allow-unwrap
            ));
        }
        // 2. The inner future still wins while the budget is live.
        if let Poll::Ready(r) = fut.as_mut().poll(cx) {
            return Poll::Ready(r);
        }
        // 3. Poll the timer only to register its waker.
        match timer.as_mut().poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(()) => {
                if tokio::time::Instant::now() < deadline {
                    // Early readiness (tokio millisecond ticks): re-arm and
                    // self-wake. A fired `Sleep` holds no waker, so `Pending`
                    // without the self-wake strands the task; the self-wake
                    // makes the next poll run the clock check (step 1) first
                    // and then poll the reset timer, which registers the
                    // waker.
                    timer.as_mut().reset(deadline);
                    cx.waker().wake_by_ref();
                    Poll::Pending
                } else {
                    // Timer ready at/after expiry: this function has no
                    // handoff priority, so return the timeout directly.
                    Poll::Ready(Err(
                        timeout_error.take().expect("timeout error taken once"), // allow-unwrap
                    ))
                }
            }
        }
    })
    .await
}

/// Counting test waker: proves the early-timer re-arm + self-wake leave no
/// strand (the re-armed timer must deliver the next wake).
#[cfg(test)]
#[derive(Default)]
pub(crate) struct WakeCounter(pub(crate) std::sync::atomic::AtomicUsize);

#[cfg(test)]
impl std::task::Wake for WakeCounter {
    fn wake(self: std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Clamp a guest-requested `camel_poll` timeout to the remaining invocation
/// deadline. `None` leaves the request unchanged; a zero or elapsed budget
/// clamps to `0`.
pub(crate) fn clamp_poll_timeout_ms(
    requested_ms: u32,
    remaining: Option<std::time::Duration>,
) -> u32 {
    match remaining {
        None => requested_ms,
        Some(r) => requested_ms.min(r.as_millis().min(u128::from(u32::MAX)) as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::WasmError;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::time::Instant;

    #[test]
    fn clamp_poll_timeout_max_with_25ms_remaining_is_25() {
        assert_eq!(
            clamp_poll_timeout_ms(u32::MAX, Some(Duration::from_millis(25))),
            25
        );
    }

    #[test]
    fn clamp_poll_timeout_expired_is_zero() {
        assert_eq!(clamp_poll_timeout_ms(u32::MAX, Some(Duration::ZERO)), 0);
        assert_eq!(clamp_poll_timeout_ms(100, Some(Duration::ZERO)), 0);
    }

    #[test]
    fn clamp_poll_timeout_no_deadline_unchanged() {
        assert_eq!(clamp_poll_timeout_ms(1234, None), 1234);
    }

    #[test]
    fn clamp_poll_timeout_keeps_smaller_request() {
        assert_eq!(clamp_poll_timeout_ms(10, Some(Duration::from_secs(5))), 10);
    }

    #[test]
    fn clamp_poll_timeout_saturates_remaining_to_u32_max() {
        let huge = Duration::from_secs(u64::from(u32::MAX) + 10);
        assert_eq!(clamp_poll_timeout_ms(u32::MAX, Some(huge)), u32::MAX);
    }

    // ── invocation_deadline ─────────────────────────────────────────────

    #[test]
    fn invocation_deadline_is_now_plus_budget() {
        let before = tokio::time::Instant::now();
        let deadline = invocation_deadline(7);
        let after = tokio::time::Instant::now();
        assert!(deadline >= before + Duration::from_secs(7));
        assert!(deadline <= after + Duration::from_secs(7));
    }

    // ── with_invoke_deadline_at ────────────────────────────────────────

    fn timeout_error(plugin: &str, timeout_secs: u64) -> WasmError {
        WasmError::Timeout {
            plugin: plugin.to_string(),
            timeout_secs,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn with_invoke_deadline_returns_timeout_for_pending_future() {
        let result: Result<(), WasmError> = with_invoke_deadline_at(
            Instant::now() + Duration::from_secs(5),
            timeout_error("p.wasm", 5),
            std::future::pending::<Result<(), WasmError>>(),
        )
        .await;
        assert!(
            matches!(result, Err(WasmError::Timeout { ref plugin, timeout_secs: 5 }) if plugin == "p.wasm"),
            "expected Timeout(p.wasm, 5), got {result:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_invoke_deadline_expired_rejects_before_polling() {
        let polled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let polled_inner = polled.clone();
        let fut = async move {
            polled_inner.store(true, std::sync::atomic::Ordering::SeqCst);
            std::future::pending::<Result<(), WasmError>>().await
        };
        let result = with_invoke_deadline_at(
            Instant::now() - Duration::from_secs(5),
            timeout_error("p.wasm", 5),
            fut,
        )
        .await;
        assert!(
            matches!(result, Err(WasmError::Timeout { .. })),
            "expired deadline must fail with Timeout, got {result:?}"
        );
        assert!(
            !polled.load(std::sync::atomic::Ordering::SeqCst),
            "expired deadline must reject before polling the future"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_invoke_deadline_no_second_poll_after_expiry() {
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ready = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stored_waker: Arc<std::sync::Mutex<Option<std::task::Waker>>> =
            Arc::new(std::sync::Mutex::new(None));

        let polls_inner = polls.clone();
        let ready_inner = ready.clone();
        let waker_slot = stored_waker.clone();
        let inner = std::future::poll_fn(move |cx| {
            polls_inner.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *waker_slot.lock().expect("waker slot lock") = Some(cx.waker().clone());
            if ready_inner.load(std::sync::atomic::Ordering::SeqCst) {
                Poll::Ready(Ok::<(), WasmError>(()))
            } else {
                Poll::Pending
            }
        });

        let fut = with_invoke_deadline_at(
            Instant::now() + Duration::from_secs(5),
            timeout_error("x", 5),
            inner,
        );
        tokio::pin!(fut);

        // One poll while the budget is live: inner polled exactly once.
        let p = std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await;
        assert!(p.is_pending(), "inner must stay pending before deadline");
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Cross the deadline WITHOUT polling `fut`, then wake it via the
        // waker the inner future stored on its only poll.
        tokio::time::advance(Duration::from_secs(10)).await;
        ready.store(true, std::sync::atomic::Ordering::SeqCst);
        let waker = stored_waker
            .lock()
            .expect("waker slot lock")
            .take()
            .expect("inner stored its waker on the first poll");
        waker.wake();

        let p = std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await;
        assert!(
            matches!(p, Poll::Ready(Err(WasmError::Timeout { .. }))),
            "expiry must win over the readied inner future, got {p:?}"
        );
        assert_eq!(
            polls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the inner future must NOT be polled a second time after expiry"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn with_invoke_deadline_returns_inner_value_before_deadline() {
        let result = with_invoke_deadline_at(
            Instant::now() + Duration::from_secs(5),
            timeout_error("x", 5),
            async { Ok::<u32, WasmError>(42) },
        )
        .await;
        assert_eq!(result.expect("inner value before deadline"), 42);
    }

    /// Injected early timer (1 s) against a 5 s deadline: proves the
    /// early-readiness branch re-arms the timer and self-wakes — the
    /// re-armed timer (not a strand) delivers the next wake.
    #[tokio::test(start_paused = true)]
    async fn with_invoke_deadline_early_timer_rearms_and_self_wakes() {
        use super::WakeCounter;

        let start = Instant::now();
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let polls_inner = polls.clone();
        let inner = std::future::poll_fn(move |_cx| {
            polls_inner.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Poll::<Result<(), WasmError>>::Pending
        });

        let fut = with_invoke_deadline_timer(
            start + Duration::from_secs(5),
            tokio::time::sleep_until(start + Duration::from_secs(1)),
            timeout_error("x", 5),
            inner,
        );
        tokio::pin!(fut);

        let counter = Arc::new(WakeCounter::default());
        let waker = std::task::Waker::from(counter.clone());
        let mut cx = std::task::Context::from_waker(&waker);

        // Poll 1: clock live, inner pending, timer (1 s) pending → no wake.
        let p = fut.as_mut().poll(&mut cx);
        assert!(p.is_pending());
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(counter.0.load(std::sync::atomic::Ordering::SeqCst), 0);

        // Advance past the injected timer, short of the deadline.
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(
            counter.0.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the fired timer must deliver exactly one wake"
        );

        // Poll 2: inner polled again; timer ready EARLY → reset + self-wake.
        let p = fut.as_mut().poll(&mut cx);
        assert!(p.is_pending());
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(
            counter.0.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "early readiness must self-wake exactly once"
        );

        // Poll 3: the reset timer registers the waker, not yet ready.
        let p = fut.as_mut().poll(&mut cx);
        assert!(p.is_pending());
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(counter.0.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Advance past the re-armed timer (5 s) and the deadline (now 6 s):
        // the wake must come from the re-armed timer — no strand.
        tokio::time::advance(Duration::from_secs(4)).await;
        assert_eq!(
            counter.0.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "the re-armed timer must deliver the wake"
        );

        // Poll 4: the clock check wins (now >= deadline), inner NOT polled.
        let p = fut.as_mut().poll(&mut cx);
        assert!(matches!(p, Poll::Ready(Err(WasmError::Timeout { .. }))));
        assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
}
