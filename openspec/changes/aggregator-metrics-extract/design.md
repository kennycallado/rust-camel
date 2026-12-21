# Design: aggregator-metrics-extract

Probe-first per mission order (bd rc-33bm9, split from rc-l1hh): decide whether a
clean mechanical extraction of the aggregator sweep/metrics block exists without
behavior change and without entangling `StepLifecycle`/`submit`/`call` logic.
Verdict: **yes, for the sweep spawn machinery only** — everything else is
type-owned state or in-place publish logic and is deliberately left (ledger
below). No redesign.

## Probe inventory (base `4aef54748`, aggregator.rs = 3610 lines)

Mission-order line numbers were taken against an older revision (~3.68k lines);
this revision shifts them. Exact locations probed on base:

| # | Item | Location (this revision) | Disposition |
|---|------|--------------------------|-------------|
| 1 | `QUEUE_DEPTH_SAMPLE_INTERVAL` const + doc (private) | :208-211 | MOVE → metrics.rs (stays private; both references — def :211, use :726 — move together) |
| 2 | `pub const CAMEL_AGGREGATOR_PENDING` / `CAMEL_AGGREGATED_SIZE` / `CAMEL_AGGREGATED_KEY` / `CAMEL_AGGREGATED_COMPLETION_REASON` | :213-216 | LEAVE (result property names, not metrics; public paths unchanged) |
| 3 | `sweep_cancel` field + doc | :269-275 | LEAVE (type state) |
| 4 | `sweep_handle` field + doc | :276-283 | LEAVE (type state) |
| 5 | `queue_metrics` field + doc | :284-288 | LEAVE (type state) |
| 6 | `Drop` last-owner sweep abort | :320-343 | LEAVE (reads `sweep_handle`; type-owned) |
| 7 | `try_new` sweep fields init (:415-417) + runtime-free comments | :396-424 | LEAVE |
| 8 | `with_queue_metrics` builder | :453-464 | LEAVE (public API; called from camel-core `splitting.rs:572`, `route_controller.rs:1245`) |
| 9 | timeout-panic error metric in `shutdown_inner` | :624-626 | LEAVE (2-line publish inside shutdown drain logic) |
| 10 | `StepLifecycle::shutdown` sweep cancel/abort | :650-673 | LEAVE (lifecycle logic) |
| 11 | `StepLifecycle::start` sweep reset | :675-691 | LEAVE (lifecycle logic) |
| 12 | `poll_ready` lazy-spawn block | :709-756 | SPLIT: gating/lock/single-spawn check stays (:709-723, :755); interval match (:724-727) and sweep loop (:735-753) MOVE via helpers |
| 13 | `queue_metrics` clone on submit path | :807 | LEAVE (feeds `spawn_timeout_task` arg) |
| 14 | `queue_metrics` arg into `spawn_timeout_task` | :969 | LEAVE |
| 15 | `spawn_timeout_task` signature param | :1246 | LEAVE (timeout machinery, not sweep) |
| 16 | timeout-panic error metric in `spawn_timeout_task` | :1328-1330 | LEAVE (same shape as #9) |
| 17 | Test doubles `ErrorRecorder` (:~2411) / `QueueDepthRecorder` (:~2628) per mission order | **DO NOT EXIST in this revision** | N/A — tests use `camel_api::test_support::RecordingMetricsCollector` (imported :1388; used :2439, :2614, :2663, :2707). Order's line refs are from an older revision. Nothing to move. |

### Sweep/metrics references in `mod tests` (aggregator.rs:1384-end)

All exercise the moved code through the public/lifecycle API only — zero test
edits required: `test_background_sweep_spawns_on_first_poll_not_construction`
(:2534, reads `sweep_handle`), `test_sweep_reports_queue_depth` (:2602,
`with_queue_metrics` + `RecordingMetricsCollector`), metrics-only-sampling test
(:2664 area), `test_transient_clone_drop_keeps_sweep_sampling` (:2698),
`sweep_shutdown_cancels_task` (:3347), `sweep_start_respawns_after_shutdown`
(:3389), `sweep_shutdown_hotswap_cancels_task` (:3423), plus queue-depth
assertions in `assert_aggregated`-style helpers (:2576). No test references
`QUEUE_DEPTH_SAMPLE_INTERVAL` or any to-be-private symbol directly.

### External references (repo-wide)

- `with_queue_metrics`: `crates/camel-core/src/lifecycle/adapters/step_compilers/splitting.rs:572`, `crates/camel-core/src/lifecycle/adapters/route_controller.rs:1245` — call through the inherent method; unaffected by the move.
- `CAMEL_AGGREGATED_SIZE` / `CAMEL_AGGREGATOR_PENDING` imported through `camel_processor::aggregator::{...}` by three verified external sites (multi-line imports; verified by grep across the full repo including `benchmarks/`):
  - `crates/camel-bench/benches/aggregate_expr.rs:29`
  - `crates/camel-processor/benches/aggregator.rs:9`
  - `benchmarks/contenders/rust-camel-lib/src/scenarios/split-aggregate.rs:100`
  - `crates/camel-processor/src/resequencer/mod.rs:57` additionally mentions `CAMEL_AGGREGATED_COMPLETION_REASON` in a naming-convention comment.
  All paths are preserved unchanged by keeping the consts defined in aggregator.rs.
- `camel-component-seda/src/depth.rs`: owns its own independent `QUEUE_DEPTH_SAMPLE_INTERVAL` (mission 789 sibling sampler); no cross-dependency.

## Wiring decision

**`crates/camel-processor/src/aggregator.rs` + `crates/camel-processor/src/aggregator/metrics.rs`**, declared as `mod metrics;` inside aggregator.rs — a private child of the **public** `aggregator` module (`crates/camel-processor/src/lib.rs:1: pub mod aggregator;`).

Repo convention check: `stream_codec.rs` + `stream_codec/` dir already uses exactly this 2018-style file-plus-sibling-dir layout in this crate; `resequencer/` uses the `mod.rs` variant. The seda sibling extraction (mission 789, landed) used `<file>.rs` + child module file with `mod depth;` and is the reviewed precedent for this exact kind of verbatim extraction.

Visibility:
- `QUEUE_DEPTH_SAMPLE_INTERVAL` stays **private** (today private in aggregator.rs; after the move both its definition and its only use live inside metrics.rs — visibility unchanged).
- `sweep_interval` helper: **private** (only caller is `spawn_maintenance_sweep`).
- `spawn_maintenance_sweep`: **`pub(super)`** (called from `poll_ready` in parent).
- New module itself is private (`mod metrics;` — never re-exported).

Public paths preserved (audit): `camel_processor::aggregator::{CAMEL_AGGREGATOR_PENDING, CAMEL_AGGREGATED_SIZE, CAMEL_AGGREGATED_KEY, CAMEL_AGGREGATED_COMPLETION_REASON}` stay defined in aggregator.rs; `AggregatorService::{with_queue_metrics, new, try_new}` stay on the inherent impl; `MetricsCollector` usage unchanged. No new public API beyond `pub(super)` items in the private module tree.

## Extraction shape (metrics.rs)

```rust
//! Aggregator maintenance-sweep machinery (TTL eviction + queue-depth sampling).
//!
//! Verbatim extraction from `aggregator.rs` (bd `rc-33bm9`) with no behavior change.

pub(super) fn spawn_maintenance_sweep(
    buckets: Arc<Mutex<HashMap<String, Bucket>>>,
    ttl: Option<Duration>,
    queue_metrics: Option<(Arc<dyn MetricsCollector>, String)>,
    cancel: CancellationToken,
) -> JoinHandle<()>
```

- Internal `sweep_interval(ttl) -> Duration` holds the interval match verbatim.
- The spawned `async move` select-loop is byte-identical to aggregator.rs:735-753.
- `Bucket` (private in the parent) is reachable from the child module via `super::Bucket` — privacy rules allow descendant access; no visibility widening of `Bucket`.
- Imports in metrics.rs follow ADR-0091 new-code norms (one module per `use`, seda `depth.rs` style): `std::collections::HashMap`, `std::sync::Arc`, `std::sync::Mutex`, `std::time::Duration`, `tokio::task::JoinHandle`, `tokio_util::sync::CancellationToken`, `camel_api::clock`, `camel_api::MetricsCollector`, `super::Bucket`.
- aggregator.rs adds `mod metrics;` + a `use` of `spawn_maintenance_sweep` (or path-qualified call); `poll_ready`'s R3-C1 gating comment stays with the gating code. After the move, aggregator.rs top-imports are re-checked for orphans (`clock`, `Duration`, `JoinHandle`, `tokio::spawn` all still used by remaining code — verified against :237/:254/:607/:959/:1247; clippy `-D warnings` backstops).

## Move evidence (executable checks)

The worker MUST verify each of the following mechanically and the reviewer MUST re-check them:

1. **Byte identity** — aggregator.rs:208-211 (the `QUEUE_DEPTH_SAMPLE_INTERVAL` const together with its doc comment) appears byte-identical inside metrics.rs. Zero character changes.
2. **Byte identity modulo reindentation and rustfmt-only whitespace** — aggregator.rs:724-727 (interval match) inside the `sweep_interval` body, and aggregator.rs:735-753 (the `async move` select loop) inside the `spawn_maintenance_sweep` body. No token added, removed, or renamed; only indentation and rustfmt-canonical spacing may differ — EXCEPT one forced token change on the interval match: its closer `};` (aggregator.rs:727, statement terminator) becomes a bare `}` because the moved match is the tail expression of `fn sweep_interval`; the match ARMS (:725-726) compare byte-identical and are the enforced invariant.
3. Wiring (NOT counted as moved lines; new code): the helper signatures, the `poll_ready` call-site wrapper, and the new module/helper doc comments.

`poll_ready`'s call site changes from
`*g = Some(tokio::spawn(async move { ... }))` to
`*g = Some(spawn_maintenance_sweep(buckets, ttl, queue_metrics, cancel))` — same four bindings, same order, with the interval match hoisted into the helper.

The R3-C1 gating rationale comment (:710-717) stays in `poll_ready` verbatim where the policy lives.

## Entanglement ledger (extracted vs deliberately left)

Extracted: items #1 and #12's spawn machinery (const, interval selection, sweep loop).
Deliberately left, with reasons: field/builder wiring (#3-#8, #13-#14 — type-owned state and public API; moving them splits an inherent impl across modules for zero benefit), lifecycle logic (#9-#11, #15-#16 — StepLifecycle and timeout machinery are separate responsibilities; the two 2-line panic-metric publish sites would gain indirection, not clarity), result-property consts (#2 — aggregation semantics, not metrics), test doubles (#17 — do not exist in this revision).

This matches the probe-first directive: extract only what has a clean mechanical seam; do not redesign.

## Test evidence plan

- Baseline `cargo test -p camel-processor` (full + `--lib`) counts recorded BEFORE the move; identical counts required after. Order cites aggregator tests = 64 — baseline run confirms.
- No new behavior tests (pure move; existing sweep/queue-depth/timeout tests are the regression net). A focused compile/visibility check is inherent in clippy + build gates.
- Worker runs `cargo fmt --check` and `cargo clippy -p camel-processor --all-targets -- -D warnings` before reporting.

## Spec disposition

**`skip_specs: true`.** Canon check results:
- `openspec/specs/eip-aggregator/spec.md:60` and `:140-165` DO specify the sweep and its StepLifecycle binding — at behavior level only (shutdown cancels the sweep, `start` respawns it after restart, HotSwap same path). No moved symbol or source location is required by any canon requirement: the extraction preserves every behavior those scenarios pin (the 7 existing sweep tests remain the proof), so no spec delta is needed and none would be valid to add.
- `openspec/specs/metrics-collection-wiring/`, `seda-component/`, `component-metrics-emission/`: no citations of `QUEUE_DEPTH_SAMPLE_INTERVAL`, `with_queue_metrics`, or `aggregator.rs` paths (grepped).
- `openspec/specs/assurance-tooling/spec.md:99` cites `crates/camel-processor/src/aggregator.rs` as a mutants `--file` targeted-run target: the target's substance is the expiry predicate (`aggregator.rs:253-255` `is_expired`) and the inline limit enforcement (:860-897 TTL retain / max-buckets / per-bucket size checks), all of which stay in aggregator.rs under this extraction — the citation remains fully valid, not merely file-survival. `.cargo/mutants.toml` / `.cargo/mutants-equivalents.toml` contain no aggregator entries (grepped) — no line-pinned mutant entries to migrate.
- The extraction is a pure refactor with no behavior delta. Adding a spec for internal module layout would widen canon. ADR-0066:297-298 cites stale line numbers (`aggregator.rs:371`, `:31`) — pre-existing drift, `docs/**` is out of bounds per mission order; noted for the park report, no action.

## Docs disposition

No docs changes. `docs/src/eip/aggregator.md` describes behavior (property names), not code layout. ADRs 0022/0066 are `docs/**` (out of bounds). CONTEXT/README cite neither the moved symbols nor the file layout.

## Risk

Pure move inside one private module tree; regression net = existing sweep tests (7 targeted) + 64 aggregator tests + workspace gates. Failure mode with highest blast radius: import orphans in aggregator.rs — caught by `clippy -D warnings` before any gate runs.
