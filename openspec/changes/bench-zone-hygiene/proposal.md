# Proposal: bench-zone-hygiene

## Why

Phase 1 of the Benchmarking & Performance Engineering Overhaul (`bd rc-ry6fw`, child `rc-ry6fw.1`, related `rc-6nqyt`). Before adding deterministic CI performance guards (Phase 2) or running a new canonical Era-3 comparative benchmark (Phases 3–5), the benchmark zones and internal Criterion benches carry accumulated hygiene debt, contract violations, and measurement bugs:

1. Five ad-hoc Criterion mission snapshots (`20261030T195324Z`, `20261031T091417Z`, `20261031T091532Z`, `20261031T191644Z`, `20261031T205833Z` from missions 453, 458, 457, and 473) sit inside `benchmarks/records/`, silently ignored by `summarize.py --check`.
2. `benchmarks/docs-m4-memory-deltas.md` violates the level-1 `benchmarks/` Zone contract (`openspec/specs/benchmark-suite/spec.md`).
3. `benchmarks/README.md` leaks internal `m1`–`m4` vocabulary (also pinned by `test_metric_default.py`) and holds internal `## Guards` prose promising the cancelled `rc-m01r9` phase-2 fix, while `crates/camel-bench/README.md` is a generic `publish = false` stub.
4. `benchmarks/harness/run-all.sh` includes inactive `multi-step/` in `META_SCENARIOS`, and `benchmarks/harness/test_summarize.py` places `PreFieldShapeRenderingTest` (6 tests) after `if __name__ == "__main__":`.
5. CI `bench-smoke` still runs `property_scaling` with `RHAI_GUARD_EXPECT_FAIL=1` even though `rc-m01r9` closed `wontfix` under ADR-0104.
6. Several internal Rust benches have measurement defects (dropped aggregator receiver channels, 12 ms real sleeps inside `iter`, missing `black_box`, per-iter setup/payload cloning, unsubscribed tracing bench, uncoordinated lock-contention workers, unstopped `CamelContext` actors).
7. `benchmarks/scenarios/COVERAGE.md`, `benchmarks/audits/startup-minimal-wrapper-asym-proposal-2026-09.md`, `benchmarks/contenders/axum-bare/Cargo.toml`, and `openspec/specs/benchmark-suite/spec.md` lag behind published Era-2 runs and current CI reality.

## What Changes

- **Included:**
  - Move the 5 ad-hoc Criterion snapshots from `benchmarks/records/` to `crates/camel-bench/evidence/` and make `summarize.py --check` fail closed on unexpected files or subdirectories lacking `run.json` (while keeping `SCHEMA.md` optional in synthetic empty/test fixtures).
  - Move `benchmarks/docs-m4-memory-deltas.md` to `benchmarks/audits/` (keeping `benchmarks/docs-investigation-strategy.md` pinned at level 1) and add a level-1 zone-contract test.
  - Confine `benchmarks/README.md` to public comparative vocabulary (updating `test_metric_default.py` to assert full-set wording in public vocabulary for `README.md` while keeping literal `m1+m2+m3+m4` checks on `run-all.sh` and `RUNBOOK.md`); rewrite `crates/camel-bench/README.md` for internal benchmark placement rules, evidence path, and accurate guard policy.
  - Fix `run-all.sh` `META_SCENARIOS` active-scenario parity against `run.sh`'s full registered scenario set (all 7 active scenarios including `t2-json`, excluding `multi-step`, rejecting empty discovery) and move `test_summarize.py`'s `__main__` guard to EOF.
  - Reconcile `property_scaling` / `RHAI_GUARD_EXPECT_FAIL=1` per ADR-0104: remove the inverted CI gate and env branch, preserve the full 13-p95 diagnostic protocol and ordinary exit-0/1 guard contract, and add `--test` smoke mode.
  - Fix internal bench defects in `camel-api`, `camel-core`, `camel-processor`, `camel-bench`, and `camel-language-rhai` with untimed measurement-integrity checks, plus reword the stale `tokio` comment in `benchmarks/contenders/axum-bare/Cargo.toml` (`rc-6nqyt`).
  - Sync `COVERAGE.md`, `startup-minimal-wrapper-asym-proposal-2026-09.md`, and `openspec/specs/benchmark-suite/spec.md`.
- **Explicitly excluded:**
  - Zero changes to `crates/**/src/**` runtime logic or public APIs.
  - No new CI allocation guards, Era-3 bump, CLI bench instrumentation changes, or container runs (owned by `rc-ry6fw.2`–`.5`).
  - Do not delete `benchmarks/scenarios/multi-step/` or move `benchmarks/docs-investigation-strategy.md`.

## Affected Crates

- `camel-api` (benches only: `exchange.rs`, `message.rs`)
- `camel-core` (benches only: `context.rs`, `lock_contention.rs`, `tracing_overhead.rs`)
- `camel-processor` (benches only: `aggregator.rs`, `choice.rs`, `circuit_breaker.rs`, `filter.rs`, `load_balancer.rs`)
- `camel-bench` (`README.md`, `evidence/`, benches: `aggregate_expr.rs`, `forced_experiment.rs`, `throughput.rs`)
- `camel-language-rhai` (bench only: `property_scaling.rs`)
- `axum-bare-fixture` (comment only in `benchmarks/contenders/axum-bare/Cargo.toml`, `rc-6nqyt`)

## Acceptance criteria

- `python3 benchmarks/harness/summarize.py --check benchmarks/records` exits 0 on the cleaned records dir and exits 1 when any unexpected file or subdirectory without `run.json` is added, while preserving empty-index synthetic test compatibility.
- All Python harness tests (`unittest discover -s benchmarks/harness -p "test_*.py"`) pass, including `PreFieldShapeRenderingTest`, negative records-check tests, `run-all.sh` `META_SCENARIOS` 7-scenario parity test, updated `test_metric_default.py`, and `test_zone_contract.py`.
- `benchmarks/README.md` contains no `m1`–`m4` technical terms outside references to `harness/CONTEXT.md` and no `## Guards` section; `crates/camel-bench/README.md` documents internal benches, placement, evidence path, and current guard policy.
- `RHAI_GUARD_EXPECT_FAIL` is removed from `.github/workflows/ci.yml` and `property_scaling.rs`; full runs preserve all 13 `p95_us` lines and ordinary exit-0/1 behavior; `--test` exits 0.
- All modified Rust benches compile cleanly (`cargo clippy --benches -- -D warnings`), pass untimed measurement-integrity assertions, and execute cleanly in `--test` / `--quick` mode.
- `bash scripts/gates-local.sh` passes with zero regressions.

## Risk budget

- Acceptable: minor shifts in historical internal Criterion micro-bench timings where broken setup/sleeps are removed from `iter` (internal diagnostic benches, not sealed comparative records).
- Out of bounds: touching any `crates/**/src/**` code, modifying sealed Era-2 `run.json`/`summary.md` records, deleting `multi-step/`, or moving `docs-investigation-strategy.md`.
