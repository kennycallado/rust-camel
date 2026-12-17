# Tasks: bench-zone-hygiene

## Phase 1: Comparative suite zone hygiene, harness fixes, and docs sync

### benchmarks/records and summarize.py

#### Task 1.1: Move ad-hoc Criterion snapshots out of benchmarks/records/ and make summarize.py --check fail closed

**Files:**
- `benchmarks/records/20261030T195324Z/` (deleted via git mv)
- `benchmarks/records/20261031T091417Z/` (deleted via git mv)
- `benchmarks/records/20261031T091532Z/` (deleted via git mv)
- `benchmarks/records/20261031T191644Z/` (deleted via git mv)
- `benchmarks/records/20261031T205833Z/` (deleted via git mv)
- `crates/camel-bench/evidence/20261030T195324Z/` (new via git mv)
- `crates/camel-bench/evidence/20261031T091417Z/` (new via git mv)
- `crates/camel-bench/evidence/20261031T091532Z/` (new via git mv)
- `crates/camel-bench/evidence/20261031T191644Z/` (new via git mv)
- `crates/camel-bench/evidence/20261031T205833Z/` (new via git mv)
- `benchmarks/harness/summarize.py` (modified)
- `benchmarks/harness/test_summarize.py` (modified)

**Steps:**
1. Create `crates/camel-bench/evidence/` and `git mv` the five ad-hoc Criterion snapshot directories (`20261030T195324Z`, `20261031T091417Z`, `20261031T091532Z`, `20261031T191644Z`, `20261031T205833Z`) from `benchmarks/records/` into `crates/camel-bench/evidence/`.
2. In `benchmarks/harness/summarize.py`, define module constant `ALLOWED_RECORDS_FILES = frozenset({"index.json", "SCHEMA.md"})`.
3. In `check_records(records_dir)` in `benchmarks/harness/summarize.py`, before calling `load_index(records_dir)`, iterate `sorted(records_dir.iterdir())`:
   - If an entry is a directory and `(entry / "run.json").is_file()` is false, print `f"error: unexpected directory without run.json in records/: {entry.name}/"` to `sys.stderr` and return `1`.
   - If an entry is not a directory and `entry.name not in ALLOWED_RECORDS_FILES`, print `f"error: unexpected top-level file in records/: {entry.name}"` to `sys.stderr` and return `1`.
   - Keep both `index.json` and `SCHEMA.md` optional when no run directories exist so empty `records/` and synthetic fixtures omitting `SCHEMA.md` remain exit 0.
4. In `benchmarks/harness/test_summarize.py`, move the `if __name__ == "__main__": unittest.main()` block from line 2659 to the very end of the file (after `PreFieldShapeRenderingTest`) so all 6 tests in `PreFieldShapeRenderingTest` execute under direct script invocation.
5. In `benchmarks/harness/test_summarize.py`, add a `RecordsAllowlistCheckTest(unittest.TestCase)` class placed before `if __name__ == "__main__":` containing:
   - `test_subdir_without_run_json_rejected`
   - `test_unexpected_top_level_file_rejected`
   - `test_empty_index_without_schema_md_passes`

**Tests:**
- `test_subdir_without_run_json_rejected`:
  - setup: temporary `records/` directory containing `index.json` (`{"index_schema_version": 1, "runs": []}`) and subdirectory `20261030T195324Z/` containing only `summary.md` (no `run.json`).
  - action: invoke `summarize.check_records(records_dir)` capturing stderr.
  - assert: exit code equals `1` and stderr contains `"20261030T195324Z"`.
  - command: `nix develop -c python3 benchmarks/harness/test_summarize.py RecordsAllowlistCheckTest -v`.
  - expected: fails before step 3, passes after step 3.
- `test_unexpected_top_level_file_rejected`:
  - setup: temporary `records/` directory containing `index.json` (`{"index_schema_version": 1, "runs": []}`) and unexpected file `notes.md`.
  - action: invoke `summarize.check_records(records_dir)` capturing stderr.
  - assert: exit code equals `1` and stderr contains `"notes.md"`.
  - command: `nix develop -c python3 benchmarks/harness/test_summarize.py RecordsAllowlistCheckTest -v`.
  - expected: fails before step 3, passes after step 3.
- `test_empty_index_without_schema_md_passes`:
  - setup: temporary `records/` directory containing only `index.json` (`{"index_schema_version": 1, "runs": []}`) and no `SCHEMA.md`.
  - action: invoke `summarize.check_records(records_dir)`.
  - assert: exit code equals `0`.
  - command: `nix develop -c python3 benchmarks/harness/test_summarize.py RecordsAllowlistCheckTest -v`.
  - expected: passes both before and after step 3 (regression guard for `test_publish.py`).
- `PreFieldShapeRenderingTest` direct execution:
  - setup: `benchmarks/harness/test_summarize.py` with `__main__` at EOF.
  - action: run `nix develop -c python3 benchmarks/harness/test_summarize.py -v`.
  - assert: output includes `test_emit_summary_renders_true_for_old_shapes` and exits `0`.
  - command: `nix develop -c python3 benchmarks/harness/test_summarize.py -v`.
  - expected: test missing from direct run before step 4, present and passing after step 4.

**Acceptance:**
- `nix develop -c python3 benchmarks/harness/summarize.py --check benchmarks/records` exits `0`.
- `nix develop -c python3 benchmarks/harness/test_summarize.py -v` runs `PreFieldShapeRenderingTest` and `RecordsAllowlistCheckTest` and exits `0`.
- `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_publish.py"` exits `0`.
- `benchmarks/records/` contains only `index.json`, `SCHEMA.md`, `20260903T084658Z/`, and `20260915T093128Z/`.

- [x] 1.1

### benchmarks/harness/run-all.sh

#### Task 1.2: Align run-all.sh META_SCENARIOS with run.sh active scenario registration

**Files:**
- `benchmarks/harness/run-all.sh` (modified)
- `benchmarks/harness/test_discover.py` (modified)

**Steps:**
1. In `benchmarks/harness/run-all.sh`, define a bash function `resolve_meta_scenarios()` placed above line 133 taking optional positional arguments `$1` (`run_sh_path`, default `benchmarks/harness/run.sh`) and `$2` (`scenarios_dir`, default `benchmarks/scenarios`).
2. Inside `resolve_meta_scenarios()`:
   - Extract registered active scenario keys from `run_sh_path` by parsing BOTH `["name"]=` entries inside the `declare -A SCENARIO_MARKER=(` associative-array block (`run.sh:165-180`) AND standalone `SCENARIO_MARKER["name"]=` assignments (`run.sh:227`, so `t2-json` is included).
   - List immediate child directories of `scenarios_dir` excluding `spike-*`, keep only names present in the registered active keys set, and sort with `LC_ALL=C`.
   - If zero active scenarios are resolved, print `"error: no active scenarios found under $scenarios_dir"` to stderr and return `1`.
   - Print the comma-separated sorted scenario names on stdout.
3. Replace lines 133–134 in `benchmarks/harness/run-all.sh` with `META_SCENARIOS="$(resolve_meta_scenarios)"` (with `set -euo pipefail` aborting on failure). Do not delete `benchmarks/scenarios/multi-step/` and do not modify explicit `--scenarios=` handling in `benchmarks/harness/run.sh`.
4. In `benchmarks/harness/test_discover.py`, add a helper `real_marker_decls()` that extracts the verbatim `declare -A SCENARIO_MARKER=(` block and all standalone `SCENARIO_MARKER["name"]=` lines from `benchmarks/harness/run.sh` (with `BENCH_PAYLOAD_BYTES=1024` seeded in the test subshell), and a helper `resolve_meta_scenarios_body()` that extracts `resolve_meta_scenarios()` verbatim from `benchmarks/harness/run-all.sh`.
5. In `benchmarks/harness/test_discover.py`, add `RunAllMetaScenariosTest(unittest.TestCase)` with two unit tests:
   - `test_meta_scenarios_matches_active_discovery_including_t2_json`
   - `test_meta_scenarios_fails_loud_when_only_inactive_dirs_exist`

**Tests:**
- `test_meta_scenarios_matches_active_discovery_including_t2_json`:
  - setup: extract `resolve_meta_scenarios()` from `benchmarks/harness/run-all.sh` and `real_marker_decls()` + `discover_body()` from `benchmarks/harness/run.sh`.
  - action: execute `resolve_meta_scenarios` against the real `benchmarks/harness/run.sh` and `benchmarks/scenarios/`, and independently execute `discover_scenarios` with `real_marker_decls()` against `benchmarks/scenarios/` followed by `(IFS=,; printf '%s\n' "${SCENARIOS[*]}")` in the subshell (matching the existing `test_discover.py` subprocess pattern).
  - assert: both exit `0`; `resolve_meta_scenarios` stdout equals the serialized `SCENARIOS` comma-joined stdout; both equal `"http-server,split-aggregate,startup-minimal,t2-json,t2-realistic-eip,xsd-validation-bridge,xslt-bridge"` (7 active scenarios including `t2-json`); `"multi-step"` is absent.
  - command: `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_discover.py" -v`.
  - expected: fails before step 2, passes after step 5.
- `test_meta_scenarios_fails_loud_when_only_inactive_dirs_exist`:
  - setup: temporary directory containing only `multi-step/` and `spike-foo/`.
  - action: execute extracted `resolve_meta_scenarios` against real `benchmarks/harness/run.sh` and the temporary directory.
  - assert: exit code is nonzero (`!= 0`), stdout is empty, stderr contains `"no active scenarios"`.
  - command: `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_discover.py" -v`.
  - expected: fails before step 2, passes after step 5.

**Acceptance:**
- `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_discover.py" -v` exits `0`.
- `bash -n benchmarks/harness/run-all.sh` exits `0`.
- `benchmarks/scenarios/multi-step/` still exists in-tree.

- [x] 1.2

### benchmarks/ level-1 Zone contract and README confinement

#### Task 1.3: Move docs-m4-memory-deltas.md to audits/, clean benchmarks/README.md, and enforce zone contract in tests

**Files:**
- `benchmarks/docs-m4-memory-deltas.md` (deleted via git mv)
- `benchmarks/audits/docs-m4-memory-deltas.md` (new via git mv)
- `benchmarks/README.md` (modified)
- `benchmarks/harness/test_metric_default.py` (modified)
- `benchmarks/harness/test_zone_contract.py` (new)

**Steps:**
1. Move `benchmarks/docs-m4-memory-deltas.md` to `benchmarks/audits/docs-m4-memory-deltas.md` via `git mv`. Leave `benchmarks/docs-investigation-strategy.md` untouched at level 1.
2. Edit `benchmarks/README.md`:
   - Rewrite lines 31–35 so they describe `bench run-all` running every active scenario across the full metric set by default (pointing to `runner/RUNBOOK.md` and `harness/CONTEXT.md` for technical metric details) without using `m1`, `m2`, `m3`, `m4`, `T-family`, `T2j`, `paired`, or `bootstrap`.
   - Remove the entire `## Guards` section (lines 49–83) and replace it with a concise `## Internal benchmarks` section pointing contributors to `../crates/camel-bench/README.md` for internal Criterion micro-benchmarks and regression guards (the hot-path surface list and guard-first policy move into `crates/camel-bench/README.md` in Task 2.1).
3. Update `benchmarks/harness/test_metric_default.py`:
   - Keep `test_docs_mention_full_set_default` asserting literal `m1+m2+m3+m4` on `RUN_ALL_SH` and `RUNBOOK_MD`.
   - Add `test_readme_mentions_full_metric_set_in_public_vocab` asserting `"full metric set"` (case-insensitive) appears in `benchmarks/README.md`, while keeping `test_no_doc_claims_m1_m2_default` checking all three docs (`RUN_ALL_SH`, `RUNBOOK_MD`, `README_MD`).
4. Create `benchmarks/harness/test_zone_contract.py` with two unit tests in `ZoneContractTest(unittest.TestCase)`:
   - `test_benchmarks_level1_entries_match_zone_contract`: runs `git ls-files -- benchmarks`, takes the first path component after `benchmarks/` and deduplicates into a `tracked` set; also checks `os.listdir(BENCHMARKS_DIR)` minus `{".cache", "results", "__pycache__"}` (`working`, ignoring `.gitignore`-d runtime caches/outputs created by `run-all.sh`); asserts BOTH `tracked` and `working` equal the exact 11-entry canonical allowlist `{"README.md", ".gitignore", "bench", "audits", "attic", "contenders", "harness", "records", "runner", "scenarios", "docs-investigation-strategy.md"}`, and asserts `benchmarks/audits/docs-m4-memory-deltas.md` exists.
   - `test_readme_public_terminology_confinement`: scans `benchmarks/README.md` (excluding lines that cite `harness/CONTEXT.md`) for forbidden technical tokens `\b(m[1-4]|M[1-4]|T2j|T-family|paired|bootstrap)\b` and `## Guards`, asserting zero matches.

**Tests:**
- `test_benchmarks_level1_entries_match_zone_contract`:
  - setup: repository `benchmarks/` directory.
  - action: compute level-1 `tracked` set via `git ls-files -- benchmarks` (first path component after `benchmarks/`) and `working` set via `os.listdir` excluding `.cache`, `results`, and `__pycache__`, and check `benchmarks/audits/docs-m4-memory-deltas.md`.
  - assert: both sets equal the 11-entry canonical Zone contract allowlist and `benchmarks/audits/docs-m4-memory-deltas.md` exists.
  - command: `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_zone_contract.py" -v`.
  - expected: fails before step 1 (lists `docs-m4-memory-deltas.md` at level 1), passes after step 1 (even before commit because `git mv` updates the index read by `git ls-files`).
- `test_readme_public_terminology_confinement`:
  - setup: `benchmarks/README.md`.
  - action: regex scan for `\b(m[1-4]|M[1-4]|T2j|T-family|paired|bootstrap)\b` and `## Guards`.
  - assert: zero matches found.
  - command: `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_zone_contract.py" -v`.
  - expected: fails before step 2, passes after step 2.
- `test_readme_mentions_full_metric_set_in_public_vocab` and existing `test_metric_default.py` suite:
  - setup: updated `benchmarks/README.md` and `benchmarks/harness/test_metric_default.py`.
  - action: run `test_metric_default.py`.
  - assert: all tests pass, `run-all.sh` and `RUNBOOK.md` still contain `m1+m2+m3+m4`, and `README.md` mentions the full metric set in public vocabulary.
  - command: `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_metric_default.py" -v`.
  - expected: fails before step 3, passes after step 3.

**Acceptance:**
- `nix develop -c python3 -m unittest discover -s benchmarks/harness -p "test_*.py" -v` exits `0` (including `test_warmup_policy.py`, `test_metric_default.py`, `test_zone_contract.py`).
- `bash benchmarks/bench run --scenarios=t2-json,split-aggregate --dry-run` exits `0`.

- [x] 1.3

### Comparative suite docs and axum-bare comment sync

#### Task 1.4: Sync COVERAGE.md, startup-minimal-wrapper-asym-proposal-2026-09.md, and axum-bare/Cargo.toml comment

**Files:**
- `benchmarks/scenarios/COVERAGE.md` (modified)
- `benchmarks/audits/startup-minimal-wrapper-asym-proposal-2026-09.md` (modified)
- `benchmarks/contenders/axum-bare/Cargo.toml` (modified)

**Steps:**
1. Update `benchmarks/scenarios/COVERAGE.md`:
   - Inspect `benchmarks/records/20260915T093128Z/run.json` to confirm the exact `(scenario, metric)` pairs present in the published Era-2 records.
   - In the `## Scenario axis (rows)` table (lines 89–102), update `T1`, `T2`, `T2j`, `T2s`, `T3`, `T4a`, and `T4b` status cells to reflect that all 7 active scenarios are registered and measured in the two published Era-2 container records (`benchmarks/records/20260903T084658Z/summary.md` and `benchmarks/records/20260915T093128Z/summary.md`), removing stale `"proposed v3"` and `"awaiting first container run"` labels.
   - In `## The matrix` (lines 123–138), mark every `(scenario, metric)` cell actually present in `benchmarks/records/20260915T093128Z/run.json` (including `T2j`×M1/M2, `T2s`×M1/M2, `T4a`×M1, `T4b`×M1) as measured (`✓ Era-2`) linking to `../records/20260915T093128Z/summary.md`, mark `T2j`/`T2s` M3/M4 as `✗ won't-measure: timer-driven, fixed throughput` (consistent with `T1`/`T2`), and update the cumulative measured cells count to match the matrix rows while keeping the Era-1 tag retrieval note intact.
   - In `## Node contender axis` (lines 151–168), update the intro and all 7 scenario rows (`node-native` and `node-fastify`) to reflect that both contenders were measured in the published Era-2 container records (`benchmarks/records/20260903T084658Z/summary.md` and `benchmarks/records/20260915T093128Z/summary.md`), noting the Era-3 D5 M3/M4 exclusion caveat for `http-server`.
2. Update `benchmarks/audits/startup-minimal-wrapper-asym-proposal-2026-09.md`:
   - Replace the top status blockquote (`STATUS: PROPOSAL — needs an oracle/owner ruling before era-3.`) with `STATUS: RESOLVED — RULE-A-MODIFIED (e_opus, 2026-09-16); see benchmarks/audits/era3-rerun-manifest-2026-09.md (WRAPPER-ASYM RULING).`, preserving the original options/analysis body below as historical decision context.
3. Update `benchmarks/contenders/axum-bare/Cargo.toml` lines 11–14 (`bd rc-6nqyt`):
   - Reword the comment above `tokio = { version = "1", features = ["rt-multi-thread", "macros", "net"] }` so it explains that this benchmark pins `tokio` directly with minimal explicit features to keep its dependency graph independent of workspace `tokio` settings, removing the stale claim that the root workspace carries `features = ["full"]`. Do NOT change the `tokio` dependency line itself.

**Tests:**
- `docs_and_manifest_sync_check`:
  - setup: modified `COVERAGE.md`, `startup-minimal-wrapper-asym-proposal-2026-09.md`, and `benchmarks/contenders/axum-bare/Cargo.toml`.
  - action: run `rg -n "proposed v3|awaiting first container run|No node cell is measured yet|open-if: first published container-hosted run" benchmarks/scenarios/COVERAGE.md`, `rg -n "needs an oracle/owner ruling" benchmarks/audits/startup-minimal-wrapper-asym-proposal-2026-09.md`, `rg -n 'features = \["full"\]' benchmarks/contenders/axum-bare/Cargo.toml`, and `nix develop -c cargo metadata --no-deps --format-version 1 > /dev/null`.
  - assert: all three `rg` checks return zero matches (exit 1), `axum-bare/Cargo.toml` still pins `tokio = { version = "1", features = ["rt-multi-thread", "macros", "net"] }`, and `cargo metadata` exits `0`.
  - command: `nix develop -c cargo metadata --no-deps --format-version 1 > /dev/null`.
  - expected: `rg` checks have hits before steps 1–3; zero hits and valid metadata after steps 1–3.

**Acceptance:**
- Zero stale `"proposed v3"`, `"awaiting first container run"`, `"No node cell is measured yet"`, or `"open-if: first published container-hosted run"` markers in `COVERAGE.md`, and every `✓ Era-2` cell (including the Node contender axis) matches `benchmarks/records/20260915T093128Z/run.json`.
- `startup-minimal-wrapper-asym-proposal-2026-09.md` banner states `RESOLVED — RULE-A-MODIFIED (e_opus, 2026-09-16)`.
- `benchmarks/contenders/axum-bare/Cargo.toml` removes the stale `features = ["full"]` comment while keeping its exact `[dependencies]` line unchanged (`cargo metadata` succeeds).

- [x] 1.4

## Phase 2: Internal benchmark cleanup, Rhai guard reconciliation, and camel-bench docs

### CI, Rhai property_scaling, and camel-bench README

#### Task 2.1: Reconcile RHAI_GUARD_EXPECT_FAIL per ADR-0104 and rewrite crates/camel-bench/README.md

**Files:**
- `.github/workflows/ci.yml` (modified)
- `crates/languages/camel-language-rhai/benches/property_scaling.rs` (modified)
- `crates/camel-bench/README.md` (modified)

**Steps:**
1. In `.github/workflows/ci.yml` (`bench-smoke` job, lines 576–579), remove the `Rhai property-scaling guard (expected-fail)` step (`RHAI_GUARD_EXPECT_FAIL: "1"`) and update the timeout comment at lines 547–548 to cite the active language evaluation guards (`eval_overhead`, `expression_eval`) rather than `rc-m01r9`.
2. In `crates/languages/camel-language-rhai/benches/property_scaling.rs`:
   - Update the module doc comment (lines 1–36) and remove the stale `TODO(rc-m01r9)` phase-2 comment at lines 100–102 to record that `rc-m01r9` closed `wontfix` under `docs/adr/0104-rhai-size-limits-lazy-views.md` (rhai 1.27 custom-type sizing), that this binary is a manual diagnostic scaling guard (exiting 0 iff all gated ratios meet envelopes, exit 1 otherwise), and that passing `--test` runs a fast single-pass `K=100` smoke evaluation exiting `0`.
   - Remove the `RHAI_GUARD_EXPECT_FAIL` environment-variable check, the inverted exit branch (lines 423–445), and `all_fail`; collapse `struct CaseReport` (lines 295–300) into a `Vec<bool>` of pass flags (removing the now-unread `shape`, `mode`, `ratio` fields so `clippy --benches -- -D warnings` stays clean), keeping `std::process::exit(if all_pass { 0 } else { 1 });` for full runs.
   - At the start of `main()`, check `std::env::args().any(|a| a == "--test")`. When `--test` is present, execute one `K_LO` (`100`) evaluation for each of `(Shape::Wide, Read)`, `(Shape::Deep, Read)`, `(Shape::Wide, Mutating)`, `(Shape::Deep, Mutating)` plus `CONTROL_SCRIPT` on `(Shape::Deep, K_LO)`, print a single `property_scaling: --test smoke ok` line, and return with exit code `0`.
   - Keep the full-run path completely intact so it continues to emit all 13 `property_scaling:` `p95_us=` lines (W/D × read/mutating × 100/1000/5000 + `D 1000 read-control`) required by `openspec/specs/rhai-engine-reuse/spec.md:41-46`.
3. Rewrite `crates/camel-bench/README.md` (replacing the `publish = false` generic stub) to document:
   - Purpose: internal Criterion micro- and integration benchmarks (`publish = false`, never added as a user dependency).
   - Placement rules: single-crate component/processor/language micro-benches live in each crate's `benches/` directory (for example `crates/camel-processor/benches/`); multi-crate integration/pipeline benches live in `crates/camel-bench/benches/`.
   - Evidence snapshots: internal Criterion mission snapshots live under `crates/camel-bench/evidence/` (never `benchmarks/records/`).
   - `## Guards` policy: preserve the hot-path surface list moved from `benchmarks/README.md` (language eval, exchange clone/property access, step dispatch, direct hop, split/aggregate per fragment, body coercion, bridge decode) and the guard-first / envelope-governance rules, while accurately describing current CI `bench-smoke` guard types (ratio/complexity guards, runner-class absolute smoke ceilings plus provenance-matched baselines — matched p95 baseline for Rhai `eval_overhead`, matched Criterion typical-estimate baseline for Simple `expression_eval` — and dormant manual status of `property_scaling` under `../../docs/adr/0104-rhai-size-limits-lazy-views.md`).
   - How to run internal benches locally (`nix develop -c cargo bench -p camel-bench --bench pipeline -- --quick`).

**Tests:**
- `property_scaling_test_flag_smoke`:
  - setup: updated `crates/languages/camel-language-rhai/benches/property_scaling.rs`.
  - action: run `nix develop -c cargo bench -p camel-language-rhai --bench property_scaling -- --test`.
  - assert: exits `0` and prints `property_scaling: --test smoke ok`.
  - command: `nix develop -c cargo bench -p camel-language-rhai --bench property_scaling -- --test`.
  - expected: runs full scaling before step 2; after step 2, exits `0` quickly once compiled (single-pass K=100 runtime under 1s).
- `property_scaling_full_run_preserves_13_p95_lines`:
  - setup: updated `crates/languages/camel-language-rhai/benches/property_scaling.rs`.
  - action: run `nix develop -c cargo bench -p camel-language-rhai --bench property_scaling` capturing combined stdout and stderr plus exit code `rc`.
  - assert: output contains all 13 distinct expected `property_scaling:` `p95_us=` keys (`(W|D) (100|1000|5000) (read|mutating)` plus `D 1000 read-control`), all 4 `GUARD-VERDICT` lines (`W read`, `D read`, `W mutating`, `D mutating`), `rc == 0` iff all 4 verdicts report `pass=true` (and `rc == 1` otherwise), and neither stdout nor stderr contains `GUARD-EXPECT-FAIL`.
  - command: `nix develop -c python3 -c 'import re, subprocess, sys; p = subprocess.run(["cargo", "bench", "-p", "camel-language-rhai", "--bench", "property_scaling"], capture_output=True, text=True); combined = p.stdout + p.stderr; assert "GUARD-EXPECT-FAIL" not in combined, combined; expected = {f"{s} {k} {m}" for s in ("W", "D") for k in ("100", "1000", "5000") for m in ("read", "mutating")} | {"D 1000 read-control"}; got = set(re.findall(r"^property_scaling: ((?:W|D) (?:100|1000|5000) (?:read|mutating|read-control)) p95_us=[0-9.]+$", p.stdout, re.M)); assert got == expected, f"missing={expected-got} extra={got-expected}"; verdicts = dict(re.findall(r"^GUARD-VERDICT ((?:W|D) (?:read|mutating)) R=[0-9.]+ envelope=[0-9.]+ pass=(true|false)$", p.stdout, re.M)); assert set(verdicts) == {"W read", "D read", "W mutating", "D mutating"}, verdicts; expected_rc = 0 if all(v == "true" for v in verdicts.values()) else 1; assert p.returncode == expected_rc, f"rc={p.returncode} expected={expected_rc}"; print("FULL_RUN_OK", p.returncode, len(got))'`
  - expected: prints `FULL_RUN_OK` and exits `0`.
- `bench_smoke_workflow_contract`:
  - setup: updated `.github/workflows/ci.yml`.
  - action: parse the `bench-smoke` job block in `.github/workflows/ci.yml`, strip comment lines, extract executable `run:` step commands and job-level keys.
  - assert: `runs-on: ubuntu-latest` and `timeout-minutes: 20` are set on non-comment lines; no `services:` key exists in `bench-smoke`; executable `run:` commands include `bash benchmarks/bench help`, `bash benchmarks/bench run --scenarios=t2-json,split-aggregate --dry-run`, `python3 benchmarks/harness/summarize.py --check benchmarks/records`, `cargo bench -p camel-bench --bench pipeline --bench body_coercion -- --quick`, `cargo bench -p camel-language-rhai --bench eval_overhead`, and `cargo bench -p camel-language-simple --bench expression_eval`; neither `RHAI_GUARD_EXPECT_FAIL` nor `property_scaling` appears anywhere in non-comment lines of `bench-smoke`.
  - command: `nix develop -c python3 -c 'import pathlib, re; lines = pathlib.Path(".github/workflows/ci.yml").read_text().splitlines(); start = lines.index("  bench-smoke:") + 1; end = next((i for i in range(start, len(lines)) if re.match(r"^  [a-zA-Z0-9_-]+:$", lines[i])), len(lines)); active = [l for l in lines[start:end] if l.strip() and not l.lstrip().startswith("#")]; assert any(l.strip() == "runs-on: ubuntu-latest" for l in active); assert any(l.strip() == "timeout-minutes: 20" for l in active); assert not any(re.match(r"^    services\s*:", l) for l in active), "services forbidden"; runs = [l.split("run:", 1)[1].strip() for l in active if re.match(r"^\s*-?\s*run:\s*", l)]; required = ["bash benchmarks/bench help", "bash benchmarks/bench run --scenarios=t2-json,split-aggregate --dry-run", "python3 benchmarks/harness/summarize.py --check benchmarks/records", "cargo bench -p camel-bench --bench pipeline --bench body_coercion -- --quick", "cargo bench -p camel-language-rhai --bench eval_overhead", "cargo bench -p camel-language-simple --bench expression_eval"]; missing = [r for r in required if r not in runs]; assert not missing, f"missing run steps: {missing}"; joined = "\n".join(active); assert "RHAI_GUARD_EXPECT_FAIL" not in joined and "property_scaling" not in joined; print("BENCH_SMOKE_CONTRACT_OK")'`
  - expected: fails before step 1 (`RHAI_GUARD_EXPECT_FAIL` / `property_scaling` present); prints `BENCH_SMOKE_CONTRACT_OK` and exits `0` after step 1.
**Acceptance:**
- `rg -n "RHAI_GUARD_EXPECT_FAIL" .github/workflows/ci.yml crates/languages/camel-language-rhai/benches/property_scaling.rs benchmarks/README.md` returns zero hits.
- `cargo clippy -p camel-language-rhai --benches -- -D warnings` exits `0`.
- `cargo bench -p camel-language-rhai --bench property_scaling -- --test` exits `0`.
- Full run of `property_scaling` emits all 13 distinct `p95_us` lines and 4 `GUARD-VERDICT` lines with `rc == 0` iff all 4 pass (and `rc == 1` otherwise), with zero `GUARD-EXPECT-FAIL` output on stdout or stderr; `bench_smoke_workflow_contract` exits `0`.
- `crates/camel-bench/README.md` no longer instructs adding `camel-bench` as a dependency and documents placement, `evidence/`, and current guards accurately.

- [x] 2.1

### camel-processor and camel-bench aggregator / circuit-breaker benches

#### Task 2.2: Fix aggregator.rs, aggregate_expr.rs, and circuit_breaker.rs measurement defects with untimed integrity checks

**Files:**
- `crates/camel-processor/benches/aggregator.rs` (modified)
- `crates/camel-bench/benches/aggregate_expr.rs` (modified)
- `crates/camel-processor/benches/circuit_breaker.rs` (modified)

**Steps:**
1. In `crates/camel-processor/benches/aggregator.rs`:
   - Import `std::hint::black_box`, `camel_api::Body`, `camel_processor::aggregator::{CAMEL_AGGREGATED_SIZE, CAMEL_AGGREGATOR_PENDING}`, and `criterion::BatchSize`.
   - Define helper `fn build_exchanges(size: usize) -> Vec<Exchange>` creating `size` exchanges with body `"msg-{i}"` and header `"corr-id" = Value::String("bucket-1".into())`.
   - Define helper `async fn send_batch(svc: AggregatorService, exchanges: Vec<Exchange>) -> Exchange` that processes every exchange via `svc.clone().oneshot(ex).await.expect("aggregator call succeeds")` and returns the last response.
   - Define helper `fn verify_batch_completion(rt: &tokio::runtime::Runtime, size: usize)` constructing a fresh `AggregatorService` with `_late_rx` kept alive and running 2 consecutive batches of `build_exchanges(size)`, asserting that for each batch the first `size - 1` responses satisfy `ex.property(CAMEL_AGGREGATOR_PENDING) == Some(&serde_json::json!(true))` and `ex.property(CAMEL_AGGREGATED_SIZE).is_none()`, and the final response satisfies `ex.property(CAMEL_AGGREGATOR_PENDING).is_none()`, `ex.property(CAMEL_AGGREGATED_SIZE) == Some(&serde_json::json!(size as u64))`, and `matches!(&ex.input.body, Body::Json(Value::Array(items)) if items.len() == size && items.first() == Some(&Value::String("msg-0".into())) && items.last() == Some(&Value::String(format!("msg-{}", size - 1))))`.
   - Inside `bench_aggregator_sizes`, per `size`: call `verify_batch_completion(&rt, size)`; then construct `AggregatorConfig`, `(late_tx, _late_rx)` (binding `_late_rx` in the loop body so it lives through `group.bench_with_input`), `SharedLanguageRegistry`, `CancellationToken`, and `svc = AggregatorService::new(config, late_tx, registry, cancel)` ONCE outside `iter`.
   - Inside `group.bench_with_input`, use `b.to_async(&rt).iter_batched(|| build_exchanges(size), |exchanges| { let svc = svc.clone(); async move { black_box(send_batch(svc, exchanges).await) } }, BatchSize::SmallInput)`.
2. In `crates/camel-bench/benches/aggregate_expr.rs`:
   - Import `std::hint::black_box`, `camel_api::Body`, `camel_processor::aggregator::{AggregateEmission, CAMEL_AGGREGATED_SIZE, CAMEL_AGGREGATOR_PENDING}`, and `criterion::BatchSize`.
   - Update the module doc comment (lines 10–11) to remove the obsolete claim that `crates/camel-processor/benches/aggregator.rs` rebuilds its service on every iteration; change `build_pipeline(size: usize)` to return `(BoxProcessor, mpsc::Receiver<AggregateEmission>)` so `_late_rx` stays alive in `bench_aggregate_expr` across the benchmark loop.
   - Define helper `fn build_exchanges(size: usize) -> Vec<Exchange>` and `async fn send_pipeline_batch(pipeline: BoxProcessor, exchanges: Vec<Exchange>) -> Exchange`.
   - Define untimed helper `fn verify_expr_batch_completion(rt: &tokio::runtime::Runtime, size: usize)` calling `build_pipeline(size)` (keeping `_late_rx` alive) and running 2 consecutive batches asserting `size - 1` pending responses (`ex.property(CAMEL_AGGREGATOR_PENDING) == Some(&serde_json::json!(true))` and `ex.property(CAMEL_AGGREGATED_SIZE).is_none()`) followed by 1 completed response (`ex.property(CAMEL_AGGREGATOR_PENDING).is_none()`, `ex.property(CAMEL_AGGREGATED_SIZE) == Some(&serde_json::json!(size as u64))`, and `matches!(&ex.input.body, Body::Json(Value::Array(items)) if items.len() == size && items.first() == Some(&Value::String("msg-0".into())) && items.last() == Some(&Value::String(format!("msg-{}", size - 1))))`).
   - In `bench_aggregate_expr`, per `size`: call `verify_expr_batch_completion(&rt, size)`, unpack `let (pipeline, _late_rx) = build_pipeline(size);`, and use `b.to_async(&rt).iter_batched(|| build_exchanges(size), |exchanges| { let pipeline = pipeline.clone(); async move { black_box(send_pipeline_batch(pipeline, exchanges).await) } }, BatchSize::SmallInput)`.
3. In `crates/camel-processor/benches/circuit_breaker.rs`:
   - Import `std::hint::black_box`.
   - Rename `fast_cycle_config()` to `zero_open_config()` with `.open_duration(Duration::ZERO)` and update the comment at lines 44–46 to explain that `Duration::ZERO` exercises the real `clock::now().duration_since(at) >= open_duration` Open -> HalfOpen transition without multi-millisecond sleeps inside `iter`.
   - Remove the `tokio::time::sleep` calls in `half_open_recovery` and `repeated_cycles`.
   - In `closed_passthrough`: hoist `CircuitBreakerConfig`, `CircuitBreakerLayer`, and `svc` ONCE outside `b.to_async(&rt).iter`; inside `iter`, execute `let svc = svc.clone(); async move { black_box(svc.oneshot(ex()).await.unwrap()) }`.
   - Add an untimed sanity check helper `fn verify_circuit_breaker_transitions(rt: &tokio::runtime::Runtime)` called at the start of `bench_circuit_breaker_states` that asserts:
     (a) with `new_config()` (`open_duration = 60s`), after `failure_threshold` failures, the next call returns `Err(CamelError::CircuitOpen(_))`;
     (b) with `zero_open_config()` (`open_duration = Duration::ZERO`), after `failure_threshold` failures on `fail_then_recover`, the next call transitions through HalfOpen to Closed and returns `Ok(_)`.

**Tests:**
- `aggregator_bench_test_mode`:
  - setup: updated `crates/camel-processor/benches/aggregator.rs`.
  - action: run `nix develop -c cargo bench -p camel-processor --bench aggregator -- --test`.
  - assert: exits `0` (untimed 2-batch `CAMEL_AGGREGATED_SIZE` check passes and Criterion `--test` completes cleanly).
  - command: `nix develop -c cargo bench -p camel-processor --bench aggregator -- --test`.
  - expected: passes after step 1.
- `aggregate_expr_bench_test_mode`:
  - setup: updated `crates/camel-bench/benches/aggregate_expr.rs`.
  - action: run `nix develop -c cargo bench -p camel-bench --bench aggregate_expr -- --test`.
  - assert: exits `0` (untimed 2-batch `CAMEL_AGGREGATED_SIZE` check passes and `_late_rx` stays alive).
  - command: `nix develop -c cargo bench -p camel-bench --bench aggregate_expr -- --test`.
  - expected: passes after step 2.
- `circuit_breaker_bench_test_mode`:
  - setup: updated `crates/camel-processor/benches/circuit_breaker.rs`.
  - action: run `nix develop -c cargo bench -p camel-processor --bench circuit_breaker -- --test`.
  - assert: exits `0` with fast prebuilt runtime (zero `tokio::time::sleep` calls; untimed `Err(CamelError::CircuitOpen(_))` and `Duration::ZERO` recovery checks pass).
  - command: `nix develop -c cargo bench -p camel-processor --bench circuit_breaker -- --test`.
  - expected: passes cleanly after step 3.

**Acceptance:**
- `cargo clippy -p camel-processor -p camel-bench --benches -- -D warnings` exits `0`.
- `cargo bench -p camel-processor --bench aggregator -- --test`, `cargo bench -p camel-bench --bench aggregate_expr -- --test`, and `cargo bench -p camel-processor --bench circuit_breaker -- --test` all exit `0`.
- `rg -n "tokio::time::sleep" crates/camel-processor/benches/circuit_breaker.rs` returns zero hits.

- [x] 2.2

### camel-api and camel-core benches

#### Task 2.3: Fix exchange.rs, message.rs, tracing_overhead.rs, lock_contention.rs, and context.rs

**Files:**
- `crates/camel-api/benches/exchange.rs` (modified)
- `crates/camel-api/benches/message.rs` (modified)
- `crates/camel-core/benches/tracing_overhead.rs` (modified)
- `crates/camel-core/benches/lock_contention.rs` (modified)
- `crates/camel-core/benches/context.rs` (modified)

**Steps:**
1. In `crates/camel-api/benches/exchange.rs`:
   - Import `std::hint::black_box` and `criterion::BatchSize`.
   - In `get_header`: pre-compute `let last_key = format!("key-{}", size - 1);` outside `iter` and wrap both `ex.input.header(black_box("key-0"))` and `ex.input.header(black_box(&last_key))` results in `black_box`.
   - In `set_header` and `set_property`: pre-build `Vec<(String, Value)>` outside `iter` and clone only in `iter_batched` setup (so `iter` measures map insertion rather than `format!` formatting), returning `black_box(ex)`.
   - In `get_property`: wrap both `ex.property(black_box("prop-0"))` and `ex.property(black_box("prop-99"))` results in `black_box`.
2. In `crates/camel-api/benches/message.rs`:
   - Import `criterion::BatchSize`.
   - In `new_bytes_1kb`, `new_bytes_10kb`, and `new_bytes_100kb`: replace `b.iter(|| Message::new(Bytes::from(black_box(data.clone()))))` with `b.iter_batched(|| data.clone(), |buf| Message::new(Bytes::from(black_box(buf))), BatchSize::SmallInput)` so `Vec::clone()` memcpy happens in untimed setup.
3. In `crates/camel-core/benches/tracing_overhead.rs`:
   - Add a module doc comment explaining that this benchmark measures local `tracing` span instrumentation overhead via `tracing_subscriber` (distinct from OpenTelemetry OTLP export overhead in `tracer.rs`).
   - Define `struct CountingWriter(Arc<AtomicUsize>)` implementing `std::io::Write` (incrementing the atomic counter by `buf.len()` and discarding bytes without I/O), clone `let writer_counter = Arc::clone(&counter);` BEFORE building the closure, and pass `move || CountingWriter(Arc::clone(&writer_counter))` to `tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE).with_writer(move || CountingWriter(Arc::clone(&writer_counter))).finish()` so `counter` remains owned for the subsequent sanity assertion (note: `.with_span_events(FmtSpan::CLOSE)` is required because `TracingProcessor` emits spans without log events).
   - Switch `rt` to `tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()` and bind `let _guard = tracing::subscriber::set_default(subscriber);` so every polled future runs with the active subscriber.
   - Run an untimed sanity call `rt.block_on(traced.call(Exchange::new(Message::new("hello")))).unwrap()` under `_guard` and assert `counter.load(Ordering::Relaxed) > 0` (proving spans are genuinely recorded by the subscriber).
   - Benchmark both `plain_10_steps` and `traced_10_steps` under `_guard` so the delta isolates span instrumentation overhead.
4. In `crates/camel-core/benches/lock_contention.rs`:
   - Import `std::hint::black_box`.
   - Inside each `workers` iteration, create `let barrier = Arc::new(tokio::sync::Barrier::new(workers as usize));`, pass `Arc::clone(&barrier)` into each spawned task, and `barrier.wait().await;` immediately before the `for _ in 0..100 { black_box(handle.route_ids().await.expect("route_ids succeeds")); }` loop so all workers contend simultaneously.
5. In `crates/camel-core/benches/context.rs`:
   - Replace `b.to_async(&rt).iter` with `b.to_async(&rt).iter_custom` running a `for _ in 0..iters` async loop: for each iteration, measure `Instant::now()` around `let mut ctx = CamelContext::builder().build().await.expect("build context");`, accumulate elapsed `Duration`, then call `ctx.abort().await;` outside the timed window (`abort()` performs destructive teardown: cancels `spawn_uptime_refresh` and shuts down controller actors so no background tasks leak across iterations).

**Tests:**
- `camel_api_benches_test_mode`:
  - setup: updated `crates/camel-api/benches/exchange.rs` and `message.rs`.
  - action: run `nix develop -c cargo bench -p camel-api --bench exchange --bench message -- --test`.
  - assert: exits `0`.
  - command: `nix develop -c cargo bench -p camel-api --bench exchange --bench message -- --test`.
  - expected: passes after steps 1–2.
- `camel_core_benches_test_mode`:
  - setup: updated `crates/camel-core/benches/tracing_overhead.rs`, `lock_contention.rs`, and `context.rs`.
  - action: run `nix develop -c cargo bench -p camel-core --bench tracing_overhead --bench lock_contention --bench context -- --test`.
  - assert: exits `0` (including the untimed `counter > 0` subscriber activity assertion in `tracing_overhead` under `FmtSpan::CLOSE`, synchronized barrier execution in `lock_contention`, and clean `ctx.abort().await` teardown in `context`).
  - command: `nix develop -c cargo bench -p camel-core --bench tracing_overhead --bench lock_contention --bench context -- --test`.
  - expected: passes after steps 3–5.

**Acceptance:**
- `cargo clippy -p camel-api -p camel-core --benches -- -D warnings` exits `0`.
- `cargo bench -p camel-api --bench exchange --bench message -- --test` exits `0`.
- `cargo bench -p camel-core --bench tracing_overhead --bench lock_contention --bench context -- --test` exits `0`.

- [x] 2.3

### camel-bench and camel-processor remaining benches

#### Task 2.4: Clean forced_experiment.rs, throughput.rs, choice.rs, filter.rs, and load_balancer.rs and run full local gates

**Files:**
- `crates/camel-bench/benches/forced_experiment.rs` (modified)
- `crates/camel-bench/benches/throughput.rs` (modified)
- `crates/camel-processor/benches/choice.rs` (modified)
- `crates/camel-processor/benches/filter.rs` (modified)
- `crates/camel-processor/benches/load_balancer.rs` (modified)

**Steps:**
1. In `crates/camel-bench/benches/forced_experiment.rs`:
   - Remove the dead `let _body = Body::Text("response".into());` allocation at line 43 inside `pure_closure_pipeline()`.
   - Remove the duplicate Level 3 (`identity_wrapped_pipeline()` and `bench_identity_wrapped()` and its `criterion_group!` entry), and renumber the remaining comments ("Level 4" -> "Level 3: Deep pipeline", "Level 5" -> "Level 4: Expression pipeline") plus the top header list (lines 4–9) to reflect the 4 distinct levels.
2. In `crates/camel-bench/benches/throughput.rs`:
   - Import `std::hint::black_box` and `criterion::BatchSize`.
   - Define helper `fn build_exchanges(msg_count: usize) -> Vec<Exchange>` and `async fn run_batch(pipeline: BoxProcessor, exchanges: Vec<Exchange>)` processing every exchange via `pipeline.clone().oneshot(ex).await.unwrap()`.
   - Remove the redundant `.take(count)` call at line 91 and rename the unused closure parameter `|b, &count|` to `|b, _|`.
   - Use `b.to_async(&rt).iter_batched(|| build_exchanges(msg_count), |exchanges| { let pipeline = pipeline.clone(); async move { run_batch(pipeline, exchanges).await; black_box(()) } }, BatchSize::SmallInput)`.
3. In `crates/camel-processor/benches/choice.rs`:
   - Import `criterion::BatchSize`.
   - In `choice_segment` (line 46): pre-compute `let key = format!("match-{i}");` when constructing each `WhenClauseSegment` and capture `key` in the `FilterPredicate` closure so `ex.input.header(&key)` performs zero `format!` allocations per evaluation; in `bench_choice_predicates`: pre-compute `let last_header = format!("match-{}", count - 1);` outside `iter` and move `segment.clone()` + `Exchange` construction into `iter_batched` setup for `no_match`, `first_match`, and `last_match`.
   - In `bench_choice_language_predicates`: move `segment.clone()` and `lang_exchange(matched)` into `iter_batched` setup for both `shapes` and `grouped_shapes`.
4. In `crates/camel-processor/benches/filter.rs`:
   - Import `criterion::BatchSize`.
   - In `bench_filter_hit_rates`: move `segment.clone()` and `Exchange` construction (using `idx` incremented in the untimed setup closure) into `iter_batched` setup so `format!` and `segment.clone()` never run inside the timed closure.
   - In `bench_filter_throughput`: move `segment.clone()` and building the `Vec<Exchange>` (with `"pass" = "yes"` header) into `iter_batched` setup, and reuse `&mut segment` across the 100-exchange loop instead of cloning `segment` 100 times inside the loop.
5. In `crates/camel-processor/benches/load_balancer.rs`:
   - Import `criterion::BatchSize`.
   - Move `seg.clone()` and building the `Vec<Exchange>` into `iter_batched` setup, and reuse `&mut seg` across the 100-exchange loop instead of cloning `seg` 100 times inside the loop.

**Tests:**
- `camel_bench_cleanup_test_mode`:
  - setup: updated `crates/camel-bench/benches/forced_experiment.rs` and `throughput.rs`.
  - action: run `nix develop -c cargo bench -p camel-bench --bench forced_experiment --bench throughput -- --test`.
  - assert: exits `0`; `rg -n "identity_wrapped_pipeline|_body = Body::Text" crates/camel-bench/benches/forced_experiment.rs` returns zero matches.
  - command: `nix develop -c cargo bench -p camel-bench --bench forced_experiment --bench throughput -- --test`.
  - expected: passes after steps 1–2.
- `camel_processor_cleanup_test_mode`:
  - setup: updated `crates/camel-processor/benches/choice.rs`, `filter.rs`, and `load_balancer.rs`.
  - action: run `nix develop -c cargo bench -p camel-processor --bench choice --bench filter --bench load_balancer -- --test`.
  - assert: exits `0`.
  - command: `nix develop -c cargo bench -p camel-processor --bench choice --bench filter --bench load_balancer -- --test`.
  - expected: passes after steps 3–5.

**Acceptance:**
- `nix develop -c cargo clippy --benches -p camel-api -p camel-core -p camel-processor -p camel-bench -p camel-language-rhai -- -D warnings` exits `0`.
- `cargo bench -p camel-bench --bench forced_experiment --bench throughput -- --test` exits `0`.
- `cargo bench -p camel-processor --bench choice --bench filter --bench load_balancer -- --test` exits `0`.
- `cargo bench -p camel-bench --bench pipeline --bench body_coercion -- --quick` exits `0` (CI smoke regression check).
- `nix develop -c bash scripts/gates-local.sh` exits `0` in the worktree (Phase 2 exit criterion from `design.md`).

- [x] 2.4
