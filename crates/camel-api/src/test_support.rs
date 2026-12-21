//! Test-only support surface for downstream crates' dev builds. Off by default;
//! enabled only via dev-dependency feature activation (ADR-0055 non-cyclic pattern).

pub mod conformance;
pub mod fenced_map;
mod metrics;

pub use metrics::{CounterRecording, MetricEvent, RecordingMetricsCollector};

pub use conformance::{ExpireClaim, run_idempotent_reservation_conformance};
pub use fenced_map::FencedMapRepository;
