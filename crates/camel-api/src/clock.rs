//! Clock and timer primitives that exist on every compilation target.
//!
//! Native targets re-export the standard library and Tokio items unchanged, so
//! behaviour there is identical to calling them directly. On
//! `wasm32-unknown-unknown` the standard `Instant::now`/`SystemTime::now`
//! panic and Tokio timers need a runtime driver; this module substitutes
//! `web-time` (JS `performance.now`/`Date.now`) and `wasmtimer`
//! (JS `setTimeout`). Use it at any site on the route compile or exchange path
//! that reads a clock or sleeps.
//!
//! Hosts such as Cloudflare Workers advance `Date.now()` and
//! `performance.now()` only on I/O, so a measured elapsed time can read zero
//! across pure CPU work. Sleeping and timeouts are not affected.

#[cfg(not(target_arch = "wasm32"))]
pub use std::time::{Instant, SystemTime, UNIX_EPOCH};
#[cfg(not(target_arch = "wasm32"))]
pub use tokio::time::error::Elapsed;
#[cfg(not(target_arch = "wasm32"))]
pub use tokio::time::{sleep, timeout};

#[cfg(target_arch = "wasm32")]
pub use wasmtimer::tokio::error::Elapsed;
#[cfg(target_arch = "wasm32")]
pub use wasmtimer::tokio::{sleep, timeout};
#[cfg(target_arch = "wasm32")]
pub use web_time::{Instant, SystemTime, UNIX_EPOCH};
