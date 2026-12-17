# Design: bench-zone-hygiene

## Approach

Clean the boundary between the comparative suite (`benchmarks/`) and internal developer benchmarks (`crates/*/benches/`, `crates/camel-bench/`) in two ordered delivery phases, fixing harness/test bugs and internal bench defects without touching any crate runtime source code.

### Key technical decisions

1. **Fail-closed `summarize.py --check` (`benchmarks/harness/summarize.py`):**
   - Define `ALLOWED_RECORDS_FILES = frozenset({"index.json", "SCHEMA.md"})`. Both are optional allowlisted top-level files: an empty `records/` dir or a synthetic fixture omitting `SCHEMA.md` (or omitting `index.json` when zero run dirs exist, matching `load_index()`) remains a green no-op; if any run dir exists without an `index.json` entry, `_index_dir_orphans()` rejects it.
   - Before checking `index.json` vs `run_dirs`, inspect every entry in `records_dir`:
     - Any non-directory whose name is not in `ALLOWED_RECORDS_FILES` -> error naming the file and return 1.
     - Any directory lacking `run.json` -> error naming the directory and return 1.
   - Relocate the 5 ad-hoc Criterion snapshots (`20261030T195324Z`, `20261031*`, from missions 453, 458, 457, and 473) via `git mv` into `crates/camel-bench/evidence/`.

2. **Active-scenario parity in `benchmarks/harness/run-all.sh`:**
   - `run.sh` declares 6 scenarios inside `declare -A SCENARIO_MARKER=(...)` (`run.sh:165-180`) and assigns `SCENARIO_MARKER["t2-json"]` separately at `run.sh:227`.
   - Extract active registered scenario keys from `run.sh` by collecting BOTH `["<name>"]=...` entries in the `SCENARIO_MARKER` block and standalone `SCENARIO_MARKER["<name>"]=...` assignments (or running a dedicated helper using `run.sh`'s `SCENARIO_MARKER` + `discover_scenarios` definitions), intersect with immediate non-`spike-*` directories under `benchmarks/scenarios/`, sort with `LC_ALL=C`, and exit nonzero if the resolved list is empty.
   - Do not modify explicit `--scenarios=` handling in `run.sh`. Add a unit test in `test_discover.py` asserting that `run-all.sh`'s `META_SCENARIOS` calculation (before `run.sh:3337-3352`'s post-registration rewrite) matches `discover_scenarios()` across all 7 active scenarios (including `t2-json`), excludes `multi-step`, and fails loud when zero active scenarios exist.
   - Move `if __name__ == "__main__": unittest.main()` in `test_summarize.py` to EOF so `PreFieldShapeRenderingTest` (6 tests) runs under direct invocation too.

3. **Zone contract & README separation:**
   - `git mv benchmarks/docs-m4-memory-deltas.md benchmarks/audits/docs-m4-memory-deltas.md`. Keep `benchmarks/docs-investigation-strategy.md` pinned at level 1 (`test_warmup_policy.py:46`).
   - Add `benchmarks/harness/test_zone_contract.py` enumerating git-tracked level-1 entries under `benchmarks/` (ignoring untracked local `results/` and `__pycache__/`) against the canonical allowlist, and asserting `benchmarks/README.md` obeys public terminology confinement.
   - Strip `m1`–`m4` prose and `## Guards` from `benchmarks/README.md`; update `benchmarks/harness/test_metric_default.py` so `README.md` is checked for full-metric-set default wording in public vocabulary (and still rejects any `m1+m2` default claim), while keeping literal `m1+m2+m3+m4` assertions on `run-all.sh` and `RUNBOOK.md`.
   - Rewrite `crates/camel-bench/README.md` codifying single-crate vs multi-crate bench placement, `crates/camel-bench/evidence/`, and the real current CI guard policy (ratio/complexity guards, runner-class absolute smoke ceilings + provenance-matched baseline checks per `.github/workflows/ci.yml:589-607` (matched p95 baseline for Rhai `eval_overhead`; matched Criterion typical-estimate baseline for Simple `expression_eval`), and `property_scaling` status under ADR-0104).

4. **ADR-0104 reconciliation for `property_scaling`:**
   - Per `docs/adr/0104-rhai-size-limits-lazy-views.md`, `rc-m01r9` closed `wontfix` because `rhai 1.27` sizes custom types as zero.
   - Remove the inverted `RHAI_GUARD_EXPECT_FAIL=1` step from `.github/workflows/ci.yml` (`bench-smoke`) and remove the `RHAI_GUARD_EXPECT_FAIL` env branch from `crates/languages/camel-language-rhai/benches/property_scaling.rs`.
   - **Full-run contract (preserved):** running `property_scaling` without `--test` runs the complete W/D × read/mutating matrix + `read-control`, prints all 13 `property_scaling: ... p95_us=...` lines (per `openspec/specs/rhai-engine-reuse/spec.md:41-46`), and exits 0 iff all 4 gated ratios meet their envelopes (exit 1 on current eager-binding master, as a dormant guard-first diagnostic).
   - **Smoke contract (`--test`):** passing `--test` executes a fast single-pass `K=100` read + mutating + `read-control` evaluation (verifying scripts compile and evaluate without error) and exits 0 so `cargo bench -- --test` works cleanly.

5. **Internal Rust benchmark fixes & untimed measurement-integrity checks:**
   - `camel-processor/benches/aggregator.rs` and `camel-bench/benches/aggregate_expr.rs`: construct `AggregatorService` / pipeline ONCE outside `iter` and hold `_late_rx` alive for the benchmark scope; prepare each batch's `Vec<Exchange>` in `iter_batched` setup (removing timed payload/exchange cloning in both benches); add an untimed pre-bench sanity check verifying two consecutive batches of `size` exchanges each produce exactly 1 completed output (`size - 1` incomplete + 1 completed with aggregated body).
   - `camel-processor/benches/circuit_breaker.rs`: hoist `CircuitBreakerLayer`/`svc` out of `closed_passthrough`; use `open_duration(Duration::ZERO)` in `half_open_recovery` and `repeated_cycles` (valid per `circuit_breaker.rs:73` `>=` check, removing 12 ms sleeps inside `iter`); add an untimed sanity check proving threshold failures trip Open (next call rejected with `Err(CamelError::CircuitOpen(_))` when `open_duration > 0`) and `Duration::ZERO` allows HalfOpen recovery (`is_ok()`).
   - `camel-api/benches/exchange.rs`: wrap `header()`/`property()` lookup results in `std::hint::black_box`, pre-compute lookup keys and `(key, value)` pairs outside `iter`.
   - `camel-api/benches/message.rs`: use `iter_batched` so `Vec::clone()` stays in setup rather than timed `iter` for `new_bytes_{1,10,100}kb`.
   - `camel-bench/benches/forced_experiment.rs`: remove dead `let _body = Body::Text(...)` in Level 1 and remove duplicate Level 3 (`identity_wrapped_pipeline` / `bench_identity_wrapped`).
   - `camel-bench/benches/throughput.rs`: remove redundant `.take(count)` and move `Vec<Exchange>` construction into `iter_batched` setup.
   - `camel-processor/benches/{choice,filter,load_balancer}.rs`: move `segment.clone()` / `seg.clone()` / `payloads.clone()` / `format!` setup out of hot `iter` loops via `iter_batched` or hoisted mutable references.
   - `camel-core/benches/tracing_overhead.rs`: run on a `current_thread` runtime with a counting sink `tracing_subscriber` installed via `tracing::subscriber::set_default`; add an untimed sanity assertion confirming `traced_10_steps` actually emits span output (`bytes > 0`) to the subscriber; document clearly that this measures local `tracing` span overhead (distinct from OpenTelemetry exporter overhead in `tracer.rs`).
   - `camel-core/benches/lock_contention.rs`: synchronize spawned workers with `Arc<tokio::sync::Barrier>` before calling `handle.route_ids().await`.
   - `camel-core/benches/context.rs`: use `iter_custom` to time only `CamelContext::builder().build().await` and call `ctx.abort().await` outside the timed window (`abort()` performs destructive teardown, cancelling `spawn_uptime_refresh` and shutting down controller actors so no background tasks leak).
   - `benchmarks/contenders/axum-bare/Cargo.toml`: update comment (`rc-6nqyt`) without modifying `[dependencies]`.

## Affected crates

- `camel-api`: `benches/exchange.rs`, `benches/message.rs`
- `camel-core`: `benches/context.rs`, `benches/lock_contention.rs`, `benches/tracing_overhead.rs`
- `camel-processor`: `benches/aggregator.rs`, `benches/choice.rs`, `benches/circuit_breaker.rs`, `benches/filter.rs`, `benches/load_balancer.rs`
- `camel-bench`: `README.md`, `evidence/` (5 moved snapshots), `benches/aggregate_expr.rs`, `benches/forced_experiment.rs`, `benches/throughput.rs`
- `camel-language-rhai`: `benches/property_scaling.rs`
- `axum-bare-fixture`: `benchmarks/contenders/axum-bare/Cargo.toml` (comment only)

## Architecture boundaries

No crate `src/` files or public traits/ports are touched. The data/control plane split (`ADR-0010`/`ADR-0045`), hexagonal architecture boundaries, and ADR-0104 (Rhai lazy-view refusal) remain unchanged. This change strictly restores the boundary between `benchmarks/` (comparative suite) and `crates/*/benches/` + `crates/camel-bench/` (internal benches).

## Phases

### Phase 1: Comparative suite zone hygiene, harness fixes, and docs sync
- **Goal:** Restore the `benchmarks/` Zone contract, tighten `summarize.py --check` to fail closed, fix `run-all.sh` `META_SCENARIOS` parity and `test_summarize.py`, clean `benchmarks/README.md` + `test_metric_default.py`, and sync `COVERAGE.md`, `startup-minimal-wrapper-asym-proposal-2026-09.md`, and `axum-bare/Cargo.toml`.
- **Dependencies:** None (existing `benchmarks/` harness and `openspec/specs/benchmark-suite/spec.md`).
- **Externally-visible types/interfaces:** `summarize.py --check` exit-1 contract on unexpected entries in `benchmarks/records/`; `benchmarks/harness/run-all.sh` `META_SCENARIOS` output; `benchmarks/README.md`.
- **Deliverable:** Clean `benchmarks/` layout, moved snapshots under `crates/camel-bench/evidence/`, updated Python harness tests (`test_summarize.py`, `test_discover.py`, `test_metric_default.py`, `test_zone_contract.py`), synced docs.
- **Exit-criteria:** `python3 benchmarks/harness/summarize.py --check benchmarks/records` exits 0; `python3 -m unittest discover -s benchmarks/harness -p "test_*.py"` and `python3 benchmarks/harness/test_summarize.py` pass completely; `bash benchmarks/bench run --scenarios=t2-json,split-aggregate --dry-run` exits 0.

### Phase 2: Internal benchmark cleanup, Rhai guard reconciliation, and `camel-bench` docs
- **Goal:** Reconcile `property_scaling` / `RHAI_GUARD_EXPECT_FAIL=1` per ADR-0104, rewrite `crates/camel-bench/README.md`, and fix measurement defects (with untimed integrity checks) across internal Criterion benches.
- **Dependencies:** Phase 1 (`crates/camel-bench/evidence/` destination established; `## Guards` removed from `benchmarks/README.md`).
- **Externally-visible types/interfaces:** `.github/workflows/ci.yml` (`bench-smoke` job), `property_scaling` `--test` flag and full-run contract, `crates/camel-bench/README.md`.
- **Deliverable:** Rewritten `crates/camel-bench/README.md`, clean CI `bench-smoke`, fixed internal benches across 5 crates.
- **Exit-criteria:** `cargo clippy --benches -p camel-api -p camel-core -p camel-processor -p camel-bench -p camel-language-rhai -- -D warnings` exits 0; every modified Criterion bench passes `--test` (exercising untimed integrity checks); `cargo bench -p camel-language-rhai --bench property_scaling -- --test` exits 0 and a full-run check confirms all 13 `p95_us` lines are still emitted; `bash scripts/gates-local.sh` exits 0.

## Alternatives considered

- **Keep `RHAI_GUARD_EXPECT_FAIL=1` in CI as an inverted canary:** Rejected because `rc-m01r9` is closed `wontfix` (ADR-0104); an inverted CI gate fails if Rhai improves and misleads contributors into thinking a phase-2 fix is pending.
- **Delete `property_scaling.rs` entirely:** Rejected because `openspec/specs/rhai-engine-reuse/spec.md` cites its 13 `p95_us` outputs for matched pre/post scaling evidence and ADR-0104 allows reopening if upstream `rhai` adds a custom-type sizing hook.
- **Delete the 5 ad-hoc Criterion snapshots from git:** Rejected to preserve historical optimization evidence for missions 453, 457, 458, and 473; relocating them to `crates/camel-bench/evidence/` keeps history intact while enforcing a clean `benchmarks/records/` boundary.
