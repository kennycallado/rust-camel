# camel-bench

Internal Rust Criterion micro- and integration benchmark crate for `rust-camel`.

> **`publish = false`** — this crate is an internal workspace member for
> performance engineering and regression detection. Never add `camel-bench` as
> a library dependency.

For cross-framework comparative benchmarks (rust-camel vs Apache Camel /
Quarkus / Node.js), see [benchmarks/README.md](../../benchmarks/README.md).

## Placement rules

- **Single-crate micro-benchmarks** live in the owning crate's `benches/`
  directory (for example `crates/camel-processor/benches/`,
  `crates/camel-api/benches/`, `crates/camel-core/benches/`,
  `crates/languages/camel-language-rhai/benches/`,
  `crates/languages/camel-language-simple/benches/`).
- **Multi-crate integration and pipeline benchmarks** (combining `camel-core`,
  `camel-processor`, `camel-api`, and language/component crates) live here in
  `crates/camel-bench/benches/`.

## Evidence snapshots

Internal Criterion before/after mission snapshots live under
[`crates/camel-bench/evidence/`](evidence/) (timestamped directories such as
`20261030T195324Z/`). Never place internal Criterion snapshots under
`benchmarks/records/` — that directory is reserved exclusively for complete
published comparative records validated by `summarize.py --check`.

## Running internal benchmarks locally

Always run through the Nix dev shell:

```bash
# Quick smoke (mirrors CI bench-smoke)
nix develop -c cargo bench -p camel-bench --bench pipeline --bench body_coercion -- --quick

# Fast correctness check without full statistical sampling
nix develop -c cargo bench -p camel-bench -- --test
nix develop -c cargo bench -p camel-processor -- --test
nix develop -c cargo bench -p camel-core -- --test
nix develop -c cargo bench -p camel-api -- --test
```

## Guards

A performance regression on a hot path costs every message. These are the
surfaces where a guard belongs:

- language eval — per-eval overhead and property conversion
- exchange clone and property access
- step dispatch
- direct hop
- split/aggregate, per fragment
- body coercion
- bridge decode

### Guard-first & envelope governance rules

- A performance bug lands a failing guard or reproducible benchmark before its
  fix.
- Envelope constants cite their `bd` ticket. Changing a threshold requires
  explicit owner approval.
- Keep `crates/**/src/**` free of benchmark-only branches; guards live in
  `benches/` targets.

### Guard shapes and current CI `bench-smoke` checks

Supported guard shapes across the workspace:

- **Ratio / complexity guards** — preferred when a workload scales across input
  size `K` because scaling ratios are largely machine-independent (currently no
  active ratio guard is enabled in CI; see the dormant `property_scaling` guard
  below).
- **Runner-class absolute smoke ceilings + provenance-matched baselines** —
  active in CI `.github/workflows/ci.yml` (`bench-smoke` job):
  - **Rhai `eval_overhead`** (`cargo bench -p camel-language-rhai --bench eval_overhead`):
    enforces shared-runner absolute smoke ceilings (`RHAI_EVAL_OVERHEAD_MAX_TRIVIAL_US`,
    `RHAI_EVAL_OVERHEAD_MAX_CHOICE_US`) plus a provenance-matched p95 baseline
    check (`RHAI_EVAL_OVERHEAD_BASELINE=benches/eval_overhead_baseline.txt`,
    skipping with a host/CPU mismatch notice on differing runners and enforcing
    `<= 110%` on matched runners).
  - **Simple `expression_eval`** (`cargo bench -p camel-language-simple --bench expression_eval`):
    enforces shared-runner absolute smoke ceilings plus a provenance-matched
    Criterion typical-estimate baseline check
    (`SIMPLE_EVAL_BASELINE=benches/expression_eval_baseline.txt`).
- **Quick Criterion smoke** — active in CI `bench-smoke`:
  `cargo bench -p camel-bench --bench pipeline --bench body_coercion -- --quick`
  verifies core multi-crate pipeline and body-coercion benchmarks compile and
  execute cleanly.

### Dormant manual diagnostic guards

- **Rhai `property_scaling`**
  ([`crates/languages/camel-language-rhai/benches/property_scaling.rs`](../languages/camel-language-rhai/benches/property_scaling.rs)):
  `bd rc-m01r9` closed `wontfix` under
  [ADR-0104](../../docs/adr/0104-rhai-size-limits-lazy-views.md) (rhai 1.27
  custom-type sizing). The binary stays available as a manual diagnostic guard
  (`cargo bench -p camel-language-rhai --bench property_scaling`, or `-- --test`
  for a fast `K=100` smoke check) and is no longer run in CI with expected-fail
  inversion.
