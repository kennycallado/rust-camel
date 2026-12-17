## ADDED Requirements

### Requirement: Records directory fail-closed guard

`benchmarks/harness/summarize.py --check` SHALL enforce a strict allowlist on
the contents of `benchmarks/records/`: top-level files SHALL be limited to
`index.json` and `SCHEMA.md` (both optional when no run directories exist — matching `load_index()` empty-records
behavior — and `SCHEMA.md` optional in synthetic test fixtures), and every top-level subdirectory SHALL
contain a `run.json` file (and match an entry in `index.json`). Any unexpected
top-level file or any subdirectory lacking `run.json` SHALL fail closed with
exit code 1 naming the offending path. Internal Criterion evidence snapshots
SHALL live under `crates/camel-bench/evidence/`, never under
`benchmarks/records/`.

#### Scenario: Unexpected subdirectory without run.json rejected

- **GIVEN** a `records/` directory containing a subdirectory `20261030T195324Z/`
  with only `summary.md` and no `run.json`
- **WHEN** `summarize.py --check <records_dir>` runs
- **THEN** it exits with code 1 and stderr names `20261030T195324Z`

#### Scenario: Unexpected top-level file rejected

- **GIVEN** a `records/` directory containing an unexpected top-level file
  `notes.md` (not `index.json` or `SCHEMA.md`)
- **WHEN** `summarize.py --check <records_dir>` runs
- **THEN** it exits with code 1 and stderr names `notes.md`

#### Scenario: Empty index without SCHEMA.md still passes

- **GIVEN** a synthetic `records/` directory containing only `index.json` with
  `"runs": []` and no `SCHEMA.md`
- **WHEN** `summarize.py --check <records_dir>` runs
- **THEN** it exits with code 0

### Requirement: Active-scenario parity in run-all metadata

`benchmarks/harness/run-all.sh` SHALL populate `meta.json`'s `scenarios` field
using only active scenarios registered in `benchmarks/harness/run.sh`'s
`SCENARIO_MARKER` map (both the initial `declare -A` block and standalone
`SCENARIO_MARKER[...]` assignments such as `t2-json`), excluding `spike-*` and
inactive scenario directories such as `multi-step/` without deleting those
fixture directories, and SHALL fail nonzero if zero active scenarios are
resolved.

#### Scenario: Inactive multi-step excluded and all 7 active scenarios included

- **GIVEN** `benchmarks/scenarios/` containing all 7 active registered
  scenarios (including `t2-json`) plus the inactive `multi-step/` directory
- **WHEN** `run-all.sh` computes `META_SCENARIOS` before invoking `run.sh`
- **THEN** `META_SCENARIOS` equals the sorted active scenario set returned by
  `run.sh`'s `discover_scenarios()` (7 scenarios including `t2-json`) and does
  not contain `multi-step`

#### Scenario: Empty active scenario resolution fails loud

- **GIVEN** a synthetic scenarios directory containing only inactive `multi-step/`
- **WHEN** `run-all.sh`'s active-scenario resolution runs against it
- **THEN** it exits nonzero with an error on stderr

## MODIFIED Requirements

### Requirement: CI bench subset

CI SHALL run a fast criterion subset (`bench-smoke` job: camel-bench
`pipeline` and `body_coercion` benches in quick mode, plus the active language
evaluation guards `camel-language-rhai` `eval_overhead` and
`camel-language-simple` `expression_eval`) on ubuntu with
`timeout-minutes: 20`, and SHALL smoke the restructured suite entrypoint by
invoking `bench help`, `bench run --scenarios=t2-json,split-aggregate --dry-run`
(no JDK required), and `python3 benchmarks/harness/summarize.py --check
benchmarks/records` in the same job. The `bench-smoke` job SHALL NOT run
`property_scaling` with an inverted `RHAI_GUARD_EXPECT_FAIL=1` gate (superseded
by ADR-0104 / `rc-m01r9` wontfix); `property_scaling` remains available as a
manual diagnostic bench preserving all 13 `p95_us` outputs and standard exit-0/1
envelope behavior on full runs, plus `--test` smoke execution exiting 0.

#### Scenario: bench-smoke job

- **GIVEN** a PR touching bench code or CI
- **WHEN** the `bench-smoke` job runs
- **THEN** `bench help`, `bench run --scenarios=t2-json,split-aggregate --dry-run`,
  `summarize.py --check benchmarks/records`, the `camel-bench` quick-mode
  benches (`pipeline`, `body_coercion`), and the active language evaluation
  guards (`eval_overhead`, `expression_eval`) execute without container services
- **AND** `bench-smoke` completes within its 20-minute timeout without invoking
  `RHAI_GUARD_EXPECT_FAIL`

#### Scenario: property_scaling manual smoke and full diagnostic contract

- **GIVEN** the `camel-language-rhai` `property_scaling` diagnostic bench
- **WHEN** invoked with `cargo bench -p camel-language-rhai --bench property_scaling -- --test`
- **THEN** it executes a fast single-pass `K=100` smoke evaluation and exits 0
- **AND** a full run without `--test` still emits all 13 `property_scaling: ... p95_us=`
  lines (wide/deep × read/mutating × 100/1000/5000 plus `read-control`) and
  exits 0 iff all gated ratios satisfy their envelopes (exit 1 otherwise, with
  no `RHAI_GUARD_EXPECT_FAIL` inversion)
