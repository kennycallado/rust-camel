//! SPIKE ONLY: a Camel HTTP ingress for Cloudflare Workers.
//!
//! `gateway` and `egress` are runtime-neutral and tested natively; the Worker
//! adapter (wasm32 only) is the single place that touches `worker` types.

pub mod egress;
pub mod gateway;

/// The route set embedded at build time.
pub const ROUTES: &str = include_str!("../routes.yaml");

/// A second route set whose `throttle` needs per-instance state accepted.
pub const ROUTES_THROTTLE: &str = include_str!("../routes_throttle.yaml");

#[cfg(target_arch = "wasm32")]
mod worker_adapter;
