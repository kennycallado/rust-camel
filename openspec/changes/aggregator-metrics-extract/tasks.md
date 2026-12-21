# Tasks: aggregator-metrics-extract

Single phase, single crate (`camel-processor`). One task: the extraction is an
atomic verbatim move — splitting it would leave a non-compiling intermediate
state. All "Tests" entries are EXISTING suites that must stay green and
unchanged (no new behavior tests per the mission order and the blessed
design.md Test evidence plan).

## camel-processor

### Task 1.1: Extract aggregator maintenance-sweep block into aggregator/metrics.rs

**Files:**
- `crates/camel-processor/src/aggregator/metrics.rs` (new)
- `crates/camel-processor/src/aggregator.rs` (modified)

**Steps:**
1. Create `crates/camel-processor/src/aggregator/metrics.rs` with a module doc
   comment in the landed seda-precedent form ("Aggregator maintenance-sweep
   machinery (TTL eviction + queue-depth sampling). Verbatim extraction from
   `aggregator.rs` (bd `rc-33bm9`) with no behavior change.").
2. Move `QUEUE_DEPTH_SAMPLE_INTERVAL` WITH its doc comment from
   `aggregator.rs:208-211` into metrics.rs BYTE-IDENTICAL (const stays
   private — after the move both its definition and its only use live inside
   metrics.rs).
3. Add a private `fn sweep_interval(ttl: Option<Duration>) -> Duration` in
   metrics.rs whose body is the match from `aggregator.rs:724-727`
   byte-identical modulo reindentation/rustfmt-only whitespace
   (with one FORCED token change: the match closer `};` becomes a bare `}` —
   after the move the match is the tail expression of `fn sweep_interval`, so
   its arms are what must compare identical):
   `match ttl { Some(ttl) => std::cmp::max(ttl / 2, Duration::from_millis(50)), None => QUEUE_DEPTH_SAMPLE_INTERVAL }`.
4. Add `pub(super) fn spawn_maintenance_sweep(buckets: Arc<Mutex<HashMap<String, Bucket>>>, ttl: Option<Duration>, queue_metrics: Option<(Arc<dyn MetricsCollector>, String)>, cancel: CancellationToken) -> JoinHandle<()>` in metrics.rs. Its body: `let interval = sweep_interval(ttl);` followed by the `tokio::spawn(async move { ... })` block from `aggregator.rs:735-753` byte-identical modulo reindentation/rustfmt-only whitespace (the select loop: `_ = cancel.cancelled() => break`, `_ = clock::sleep(interval)` arm with `guard.retain` under `if let Some(ttl)` and `metrics.set_queue_depth(label, guard.len())` under `if let Some((metrics, label)) = queue_metrics.as_ref()`). Document the helper (params + the single-spawn contract is owned by the caller, not the helper).
5. metrics.rs imports, one module per `use` (ADR-0091 new-code norms, seda
   `depth.rs` style): `std::collections::HashMap`, `std::sync::Arc`,
   `std::sync::Mutex`, `std::time::Duration`, `tokio::task::JoinHandle`,
   `tokio_util::sync::CancellationToken`, `camel_api::clock`,
   `camel_api::MetricsCollector`, and `super::Bucket` (private parent item —
   child modules may use it; do NOT widen Bucket's visibility). Add no other
   imports; if clippy reports an orphaned import inside metrics.rs remove
   exactly that import.
6. In `aggregator.rs`: declare `mod metrics;` (private, never re-exported) at
   the top of the file's module items, and replace `aggregator.rs:709-756`
   `poll_ready`'s spawn block with the gating-preserving call: keep the R3-C1
   gating comment :710-717 verbatim, keep `let ttl = self.config.bucket_ttl;`,
   the `if ttl.is_none() && self.queue_metrics.is_none()` early return, the
   `let mut g = self.sweep_handle.lock()...` + `if g.is_none()` single-spawn
   check, then bind `let buckets = Arc::clone(&self.buckets);`, the
   `sweep_cancel` clone, `let queue_metrics = self.queue_metrics.clone();` and
   assign `*g = Some(spawn_maintenance_sweep(buckets, ttl, queue_metrics,
   cancel));` (call via `metrics::spawn_maintenance_sweep` or a `use`
   import — either wiring, but the four bindings keep their order).
7. Leave UNCHANGED (deliberate ledger from blessed design.md): the
   `CAMEL_AGGREGAT*` consts :213-216, `sweep_cancel`/`sweep_handle`/
   `queue_metrics` fields, `Drop`, `try_new`, `with_queue_metrics`,
   `shutdown_inner`'s :624-626 panic metric, `StepLifecycle::shutdown`/`start`,
   `spawn_timeout_task` :1246/:1328-1330, and all of `mod tests`. Do NOT touch
   any other file in the repo.
8. BEFORE editing, snapshot the pre-move file:
   `cp crates/camel-processor/src/aggregator.rs /home/shared/tmp/aggregator-metrics-extract/aggregator-pre-move.rs`.
   After the move, verify byte-identity mechanically against that snapshot
   (the snapshot is immune to the line shifts the `mod metrics;` insertion
   causes) and include the three diffs verbatim in the report:
   (a) `diff /home/shared/tmp/aggregator-metrics-extract/aggregator-pre-move.rs
   crates/camel-processor/src/aggregator.rs` — the ONLY deletions are the
   :208-211 const+doc lines, the :724-727 interval match, and the :735-753
   spawn block; the only additions are the `mod metrics;` declaration, the
   helper import/call wiring, and nothing else.
   (b) const + doc BYTE-IDENTICAL (zero diff, no stripping):
   `diff <(sed -n '208,211p' /home/shared/tmp/aggregator-metrics-extract/aggregator-pre-move.rs) <(sed -n '/^\/\/\/ Sampling cadence/,/^const QUEUE_DEPTH_SAMPLE_INTERVAL/p' crates/camel-processor/src/aggregator/metrics.rs)`.
   (c) moved expressions byte-identical modulo reindentation — compare the
   WRAPPER-FREE interiors, stripped of leading whitespace, expecting an EMPTY
   diff: loop interior
   `diff <(sed -n '736,752p' /home/shared/tmp/aggregator-metrics-extract/aggregator-pre-move.rs | sed 's/^[[:space:]]*//') <(sed -n '/tokio::spawn(async move {/,/^    })$/p' crates/camel-processor/src/aggregator/metrics.rs | sed '1d;$d' | sed 's/^[[:space:]]*//')`;
   interval match ARMS ONLY (the closer `};` → `}` is a forced token change,
   per step 3 — comparing whole lines here would fail on a correct
   extraction):
   `diff <(sed -n '725,726p' /home/shared/tmp/aggregator-metrics-extract/aggregator-pre-move.rs | sed 's/^[[:space:]]*//') <(sed -n '/match ttl {/,/^    }$/p' crates/camel-processor/src/aggregator/metrics.rs | sed '1d;$d' | sed 's/^[[:space:]]*//')`.
   (Do NOT compare whole wrapper lines — `*g = Some(tokio::spawn(async move {`
   / `}));` exist only on the aggregator.rs side by design; compare the
   interiors as above.)
9. Run from the worktree with
   `CARGO_TARGET_DIR=/home/shared/tmp/aggregator-metrics-extract/target`:
   `cargo fmt --check --all`, `cargo clippy -p camel-processor --all-targets
   -- -D warnings`, `cargo test -p camel-processor --lib aggregator`
   (substring filter matches the `aggregator::tests::` module; expect 64
   passed), `cargo test -p camel-processor` (expect lib 1061 +
   content_enricher 4 + cooperative_branches 23 + fanout_drainclaim 3 +
   json_schema_validate 16 + transform_handler_owned_regression 2, 0 failed
   — identical to the pre-move baseline), and `cargo check -p camel-bench
   --benches` plus `cargo check -p rust-camel-lib-fixture` (public-path
   importer compile evidence). Fix any failure caused by the move;
   a failure NOT caused by the move is reported, never silently patched.

**Tests:** (existing suites — regression net; NO new tests; counts must equal the recorded baseline)
- `test_background_sweep_spawns_on_first_poll_not_construction`: service with `bucket_ttl` → construct then first `poll_ready` → `sweep_handle` is `None` before, `Some` after (proves the moved spawn still fires lazily from the new helper).
- `test_sweep_reports_queue_depth`: service with `bucket_ttl` + `with_queue_metrics(RecordingMetricsCollector, label)` → open a group, await a sweep tick, complete it, await again → recorded `camel_queue_depth` goes positive then back to 0 (proves the moved sampling arm + label).
- metrics-only sampling test (no `bucket_ttl`, `queue_metrics` set): service → `poll_ready` → sweep spawned and samples at the 250 ms `QUEUE_DEPTH_SAMPLE_INTERVAL` cadence without evicting (proves the moved interval selection).
- `sweep_shutdown_cancels_task` / `sweep_start_respawns_after_shutdown` / `sweep_shutdown_hotswap_cancels_task`: lifecycle shutdown/start/hotswap → handle taken + token cancelled / respawned (proves the moved loop still binds to the passed cancel token).
- Command: `cargo test -p camel-processor --lib aggregator` (substring filter on the `aggregator::tests::` module path) → expected 64 passed; 0 failed (identical to baseline).
- Command: `cargo test -p camel-processor` → expected lib 1061 + per-suite counts above; 0 failed.

**Acceptance:**
- `crates/camel-processor/src/aggregator/metrics.rs` exists, holds ONLY the const, `sweep_interval`, `spawn_maintenance_sweep`, their docs, and the listed imports; module is declared `mod metrics;` in aggregator.rs and is private (no `pub mod`, no re-export).
- `git diff` on aggregator.rs touches ONLY the poll_ready block, the removed :208-211 const+doc lines, and the `mod metrics;`/`use` wiring — zero other hunks.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0; no new `unwrap()` (existing `unwrap_or_else(|e| e.into_inner())` pattern preserved verbatim where the moved loop locks).
- `cargo test -p camel-processor` counts identical to baseline (lib 1061, aggregator filter 64, full suite per step 9), 0 failed.
- Public paths intact: `camel_processor::aggregator::{CAMEL_AGGREGATOR_PENDING, CAMEL_AGGREGATED_SIZE, CAMEL_AGGREGATED_KEY, CAMEL_AGGREGATED_COMPLETION_REASON}` still resolve (compile evidence: `cargo check -p camel-bench --benches` exits 0 — covers camel-bench/benches/aggregate_expr.rs:29 and, transitively, the camel-core `with_queue_metrics` callers; `cargo check -p rust-camel-lib-fixture` exits 0 — covers benchmarks/contenders/rust-camel-lib/src/scenarios/split-aggregate.rs:100; camel-processor/benches/aggregator.rs:9 is covered by `clippy --all-targets` in step 9 and `cargo build --workspace` at the merge gate).
- No file outside `crates/camel-processor/src/` and the change dir modified.

- [x] 1.1
