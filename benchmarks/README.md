# Benchmarks

Comparative benchmark suite for rust-camel. This README uses the public
vocabulary only: run (corrida), scenario (escenario), contender
(contendiente), date (fecha), record (registro). Technical depth lives in
[harness/CONTEXT.md](harness/CONTEXT.md). To add a new scenario or a new
contender, follow the recipes in
[scenarios/README.md](scenarios/README.md).

## What a run is

A run measures one or more scenarios on this host. Each scenario is a
workload; each contender is a system under test. A run produces raw
measurements for every scenario/contender cell.

## How to start a run

```bash
bench run --scenarios=<scenario>[,<scenario>...] [flags...]
```

`bench run` passes through to the harness with identical flags and
environment. See `bench help` for subcommands.

For the full canonical record (all scenarios AND all metrics):

```bash
bench run-all
```

A bare `bench run-all` runs every active scenario across the full metric set
by default (cold start, warm latency, sustained throughput, and memory
growth). Explicit `--metric=` subsets remain a developer knob for focused
runs. See [runner/RUNBOOK.md](runner/RUNBOOK.md) §4 and
[harness/CONTEXT.md](harness/CONTEXT.md) for technical metric details.

## Where records live

Completed runs land in `records/`, one directory per run, indexed by date
in `records/index.json`. Each record holds the run's summary and per-cell
measurements.

Evidence caveat: `rc-0jkf2` and `rc-087hq` (both DEFERRED) must land before
bench records are cited as release evidence.

## Where contenders live

`contenders/` holds the consolidated contender builds: the single
`rust-camel-lib` crate and the shared node runtime dir (one
`node_modules` for all node contenders).

## Internal benchmarks

Internal Rust Criterion micro-benchmarks, regression guards, and the
guard-first performance policy live in
[crates/camel-bench/README.md](../crates/camel-bench/README.md).

## Where technical depth lives

Methodology and design decisions are documented in
[harness/CONTEXT.md](harness/CONTEXT.md) — read it before interpreting any
record.
