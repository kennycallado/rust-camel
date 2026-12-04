//! Clock and timer primitives that exist on every compilation target.
//!
//! Native targets re-export the standard library and Tokio items unchanged, so
//! behaviour there is identical to calling them directly. On
//! `wasm32-unknown-unknown` the standard `Instant::now`/`SystemTime::now`
//! panic and Tokio timers need a runtime driver; this module substitutes
//! `web-time` (JS `performance.now`/`Date.now`) for the clocks and
//! `gloo-timers` (JS `setTimeout`) for sleeping. Use it at any site on the
//! route compile or exchange path that reads a clock or sleeps.
//!
//! Hosts such as Cloudflare Workers advance `Date.now()` and
//! `performance.now()` only on I/O, so a measured elapsed time can read zero
//! across pure CPU work. For that reason sleeping is NOT built on clock
//! arithmetic: a timer that re-checks the frozen clock never fires while the
//! caller waits on a subrequest (observed with `wasmtimer`), whereas a plain
//! `setTimeout` does.

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Instant, SystemTime, UNIX_EPOCH};
#[cfg(not(target_arch = "wasm32"))]
pub use tokio::time::error::Elapsed;
#[cfg(not(target_arch = "wasm32"))]
pub use tokio::time::{sleep, timeout};

#[cfg(target_arch = "wasm32")]
pub use web_time::{Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub use self::wasm::{Elapsed, sleep, timeout};

#[cfg(target_arch = "wasm32")]
mod wasm {
    use std::fmt;
    use std::future::Future;
    use std::time::Duration;

    use futures::future::{self, Either};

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
        let (mut tx, rx) = futures::channel::oneshot::channel::<()>();
        wasm_bindgen_futures::spawn_local(async move {
            let timer = gloo_timers::future::sleep(duration);
            futures::pin_mut!(timer);
            let cancelled = tx.cancellation();
            futures::pin_mut!(cancelled);
            if let Either::Left(((), _)) = future::select(timer, cancelled).await {
                let _ = tx.send(());
            }
        });
        let _ = rx.await;
    }

    pub async fn timeout<F: Future>(duration: Duration, future: F) -> Result<F::Output, Elapsed> {
        futures::pin_mut!(future);
        match future::select(future, Box::pin(sleep(duration))).await {
            Either::Left((output, _)) => Ok(output),
            Either::Right(((), _)) => Err(Elapsed(())),
        }
    }
}
