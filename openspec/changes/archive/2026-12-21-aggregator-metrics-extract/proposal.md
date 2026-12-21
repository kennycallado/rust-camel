# Proposal: aggregator-metrics-extract

## Why

`crates/camel-processor/src/aggregator.rs` (3610 lines on base `4aef54748`) carries the dashboard-observability T3.3 maintenance-sweep and queue-metrics block inline: the 250 ms sampling cadence const, the lazy sweep spawn inside `poll_ready`, and the `queue_metrics` field/builder wiring. This is the follow-up half of rc-l1hh (bd `rc-33bm9`, split from rc-l1hh on 2026-12-21) whose SEDA sibling landed as a verbatim `depth.rs` extraction (mission 789). The maintenance-sweep loop is self-contained (owns its select loop; touches only the buckets map, a cancel token, and the optional collector), so a clean mechanical seam exists and the aggregator file shrinks toward single-responsibility without behavior change.

## What Changes

- Extract, verbatim, into a new child module `crates/camel-processor/src/aggregator/metrics.rs`:
  - `QUEUE_DEPTH_SAMPLE_INTERVAL` const (aggregator.rs:208-211) — stays private, as today.
  - a `sweep_interval(ttl)` helper holding the interval match (aggregator.rs:724-727) verbatim.
  - a `spawn_maintenance_sweep(buckets, ttl, queue_metrics, cancel) -> JoinHandle<()>` helper holding the sweep loop (aggregator.rs:735-753) verbatim.
- `poll_ready` keeps its lazy-spawn gating, locking, and single-spawn check; it calls the new helper.
- Public surface unchanged: `pub const CAMEL_AGGREGAT*` paths stay defined in `aggregator` (they are aggregation result property names, not metrics machinery; three verified external importers — `camel-bench/benches/aggregate_expr.rs:29`, `camel-processor/benches/aggregator.rs:9`, `benchmarks/contenders/rust-camel-lib/src/scenarios/split-aggregate.rs:100` — keep their `camel_processor::aggregator::` paths), `with_queue_metrics` stays on `AggregatorService` (callers: camel-core `splitting.rs:572`, `route_controller.rs:1245`), `MetricsCollector` trait import unchanged.

Explicitly excluded (deliberately left, see design.md probe):
- `queue_metrics` struct field, `with_queue_metrics` builder, `try_new`/`Drop`/`shutdown`/`start` wiring — type-owned state, not separable without redesign.
- The two 2-line timeout-panic `increment_errors` publish sites (shutdown path aggregator.rs:624-626, `spawn_timeout_task` :1328-1330) — in-place publish inside non-metrics logic; extraction adds indirection only.
- Test doubles named `ErrorRecorder`/`QueueDepthRecorder` in the mission order do not exist in this revision: tests use `camel_api::test_support::RecordingMetricsCollector` (aggregator.rs:1388). Nothing to move.
- The `CAMEL_AGGREGAT*` result-property consts (aggregator.rs:213-216).

## Acceptance criteria

- New `aggregator/metrics.rs` holds the const + helpers. Move evidence is executable: the const + doc comment (aggregator.rs:208-211) byte-identical; the interval match (:724-727) and sweep loop (:735-753) byte-identical modulo reindentation and rustfmt-only whitespace; helper signatures, call-site wrapper, and new docs are separate wiring.
- `poll_ready` behavior identical: same gating, same interval selection, same spawn semantics.
- No behavior change: no changed timings, interval values, labels, or meters.
- `cargo test -p camel-processor` suites green and unchanged (recorded counts before/after; baseline captured pre-move).
- `cargo build --workspace`, `cargo test --workspace --lib`, hexagonal boundary suite, `cargo clippy -p camel-processor --all-targets -- -D warnings`, `cargo fmt --check --all`, and `bash scripts/gates-local.sh` all pass; `openspec validate` valid with `skip_specs: true`.

## Risk budget

Low: single crate, pure move, no new public API beyond `pub(super)` items inside the private `aggregator` module tree. Out of bounds: redesigning the sweep, changing `StepLifecycle`/`submit`/`call` logic, touching docs/** or other crates, widening canon.

## Affected crates

- `camel-processor` only (+ openspec change dir).

Bd: rc-33bm9
