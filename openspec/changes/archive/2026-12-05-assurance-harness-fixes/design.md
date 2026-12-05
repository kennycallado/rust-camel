# Design: assurance-harness-fixes

Two independent fixes, one coherent slice in the assurance tooling family. No crate source, no new dependency. Normative context: ADR-0077 (OpenSpec specs are the canonical authority) and the canonical `openspec/specs/assurance-tooling/spec.md`, which pins the wrapper synopsis and unit-test obligations — this change ships a `## MODIFIED Requirements` delta for that spec instead of `skip_specs`.

## Approach

### Fix 1 — features passthrough + live stderr (rc-tb4yn)

The wrapper (`scripts/xtask/src/mutants.rs`) mirrors clap fields of the `Mutants` command (`main.rs:330`) into `MutantsArgs` and builds the child argv in `mutants_argv` (`:65`). Add:

- clap field `features: Option<String>` on `Commands::Mutants` (`--features <LIST>`, doc: "space or comma separated feature list forwarded to cargo-mutants");
- `MutantsArgs.features: Option<String>`, threaded through `main.rs:1169`;
- `mutants_argv`: when `features` is `Some`, append `["--features", <list>]`; when `Some` but empty/whitespace-only, return a usage error — never silently dropped;
- no conflict rule with `--file`/`--diff`: probed on cargo-mutants 27.1.0 (`--help`), `--features` is a top-level build option independent of `--no-config`/`--file` — the selectors compose. Pinned by tests; the mission's alternative (`mutants_argv_rejects_features_with_diff`) is deliberately not chosen.

**Live stderr in `--json` mode.** Today `run` captures child stdout+stderr via `Command::output` (`mutants.rs:261-274`) and replays stderr only at exit — a step that dies at minute 66 leaves a silent log. Change the `--json` path: spawn with `stdout(Stdio::piped()).stderr(Stdio::inherit())`, and drain child stdout through a **relay helper taking the reader and a sink**: `run` passes `io::stderr()` as the sink (preserving the "stdout carries only wrapper JSONL" contract), the unit test passes a `Vec<u8>` sink (libtest cannot capture `eprint!` on stable, hence injection); the exit status comes from `Child::wait()`, `classify_exit` is unchanged (`stderr(Stdio::inherit())` itself stays a code-review property — not unit-assertable). Non-json path unchanged. Incident-class coverage: **runner survives, step/tool dies** → live stderr + `if: always()` summary (memory, dmesg OOM/kill traces, stderr tail, attempt record) fire and diagnose. **Runner torn down (the observed 143)** → nothing in-job survives; the streamed step log is the only evidence, which is exactly why streaming matters. Limits are recorded in the design, not papered over.

**Killing power under `--features schema`.** `schema_set_body_data_restricts_literal_branch` (`route_ast.rs:2657-2681`) kills `:829`×4 and `:837`; `:833`×4 change nothing any test asserts (schemars uses `schema_id` only as a uid — no test by design); `:357` remains a genuine gap with its own follow-up; `:111`/`:118` are equivalent. Expected evidence: **caught 5 of 12, missed 7** (4 uid no-ops + 1 gap + 2 equivalent). The mission order's "10 of 12" conflated the 10 non-equivalent survivors with killable ones; reaching 10 would require tests the order forbids. The deviation is recorded in the park.

### Fix 2 — baseline split that contains a kill (rc-adxy9)

**Split.** A first job `mutants-baseline-matrix` (ubuntu-latest, ~1 min) parses `examine_globs` from `.cargo/mutants.toml` with python3 `tomllib` (stdlib on ubuntu-latest ≥ 3.11) and writes `matrix={"file":[...]}` to `$GITHUB_OUTPUT`; `mutants-baseline` becomes a matrix job over `fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file` with **`strategy.fail-fast: false`** (GitHub's default cancels siblings on first failure, which would defeat the split; repo precedent: `bridge-jvm-tests.yml:24-25`). Single source of truth stays the toml (`mutants_baseline_globs_pinned` untouched); no duplicated glob list.

**Per-leg run.** `xtask mutants --file <glob> --json` — the toml carries only `examine_globs`, so `--no-config --file <literal path>` is behaviorally identical to config-scope filtering. The run step records its exit (`ec=0; … | tee run.json || ec=$?; echo "exit=$ec" > target-mutants/exit-code` — errexit-safe under GitHub's default `bash -e {0}`, where a `${PIPESTATUS[0]}` read after a failing pipeline never runs) and uploads it with the leg; `${{ matrix.file }}` is passed via `env:` rather than inline interpolation. Each leg uploads `art-mutants-baseline-<slug>` (slug = path with `/` → `-`; the slug step sits right after checkout with `if: always()` so a failed leg still uploads under its own name), `if-no-files-found: error`. A kill now loses one file, not the month.

**Diagnose.** The run step tees the wrapper's (now live) stderr to `target-mutants/stderr.log`; an `if: always()` summary step appends to `$GITHUB_STEP_SUMMARY`: `free -m`, `sudo dmesg | grep -iE 'oom|killed process' | tail`, the stderr tail (50 lines), and the leg's exit record. Covers step-level/tool-level death; worker teardown retains only the streamed step log (recorded limit).

**No retry.** The order's "retry once on exit 143" cannot fire for the observed incident: the teardown killed the step's bash before any loop, and both `if: always()` followers were skipped (run 47502439950 job 145619241787 timeline). A cargo-mutants-level kill surfaces as wrapper exit 1 (`classify_exit(None)` → Err → xtask exit 1), not 143 — an in-step 143 match would be dead code. Retry is descoped to a follow-up bd (needs a job-level mechanism: a second matrix job gated on the first's result). The split + per-file `INFRA_MISSING` contain the damage; that is the honest fix this change ships.

**Cache.** Cache keys are identical across legs (`cargo-mutants-root-<ver>-<os>`, rust-cache restore-keys with no `matrix` reference) — matrix legs share the install cache; the shape test pins key shapes to prevent per-leg duplication.

**Report.** `assurance-report-body.sh`: resolve every `art-mutants-baseline-*/outcomes.json`, merge their `.outcomes[]` keeping exactly **one** `Baseline` scenario entry (each leg's outcomes carries one; a plain concat would inflate `tested` by legs−1), and reuse the existing counts/survivor logic unchanged — `tested` stays `mutants + 1`. Expected-glob list comes from the report job's own checkout root (`.cargo/mutants.toml` at the repo root, the same resolution the `.github/assurance-monthly.json` precedent uses under `$ARTIFACTS_ROOT` = checkout cwd); each absent leg prints `MISSING baseline leg: <file>` and feeds the coarse `INFRA_MISSING` token `baseline`. **Pinned grammar**: `INFRA_MISSING` remains the space-joined subset of exactly `baseline rotating fuzz` (existing tests pin `"baseline rotating fuzz"` for total absence — unchanged). **Leg completeness**: presence alone is insufficient — reproduced on cargo-mutants 27.1.0, a SIGTERM'd run flushes a parseable `outcomes.json` with fewer outcomes and `"end_time": null`, and a failed unmutated baseline leaves a parseable file with zero mutant outcomes; in both cases the `if: always()` upload ships the file and silent partial counts would follow. A leg counts as evidence only if its `exit-code` record is `0`; outcomes present but record absent/non-zero → `PARTIAL baseline leg: <file> (run did not complete)`, survivors already observed are still listed, token `baseline` is set. `MISSING baseline leg: <file>` stays for absence, and torn JSON remains a `jq_q` exit-4 real error — the existing contract, now with 3× exposure and no issue published that month (recorded limit). **Byte-identity**: the `<!--baseline-data-->` markers and survivor `.name` rendering are unchanged; the offline test gains an all-present 3-leg fixture (one Baseline entry per leg, asserting the exact counts line and byte-identical markers), a one-leg-missing fixture, and a present-but-incomplete fixture asserting `INFRA_MISSING=baseline`. `scripts/tests/assurance-report-body-test.sh` is extended before the script changes. Rotating evidence remains presence-only (recorded limit, D7 follow-up).

**Shape lint.** `scripts/tests/assurance-workflow-shape-test.sh` asserts: rotating step reads `mutants_rotating_features` and appends `--features` only when non-empty; `mutants-baseline` uses `fromJSON(needs.mutants-baseline-matrix...)` with `fail-fast: false`; the setup step parses `.cargo/mutants.toml`; cache keys contain no `matrix` reference; no retry loop exists; summary steps are `if: always()`. Wired into ci.yml's `quality` job beside `assurance-report-body-test.sh` (one step).

## Affected crates

None (workspace untouched). Tooling: `scripts/xtask` (`mutants.rs` + `main.rs` clap arm), `.github/workflows/assurance-monthly.yml`, `.github/assurance-monthly.json`, `scripts/assurance-report-body.sh`, `scripts/tests/*.sh`, ci.yml wiring, `openspec/specs/assurance-tooling/spec.md` via the delta.

## Architecture boundaries

Runtime / DSL / Components / Services / Languages / Functions untouched — CI assurance tooling only. Anti-obstruction policy preserved and extended: findings never fail the workflow; per-file `INFRA_MISSING` keeps "missing evidence = infra failure" semantics under the split; no thresholds.

## Design decisions

- D1 features orthogonal to selectors; empty value rejected loudly; passthrough verbatim (park states the chosen conflict-rule behavior).
- D2 rotating features live in `.github/assurance-monthly.json`. **Dispatch-override rule**: the `rotating_file` workflow_dispatch input overrides the FILE only; features always come from the json (one source of truth — to change features, edit the json). Documented in the yml.
- D3 dynamic matrix from the toml; `fail-fast: false`; setup job emits JSON.
- D4 per-leg artifacts `art-mutants-baseline-<slug>` with a `exit-code` record (`ec=0; … | tee run.json || ec=$?; echo "exit=$ec" > target-mutants/exit-code` — errexit-safe under `bash -e {0}`; `env:` interpolation; slug step `if: always()` right after checkout); report merges with exactly one Baseline entry; `INFRA_MISSING` grammar pinned; `MISSING`/`PARTIAL` per leg (exit-code = 0 is the evidence bar); all-present / one-missing / present-but-incomplete fixtures.
- D5 no in-step retry (descoped, follow-up bd); live stderr streaming + `if: always()` summary cover the diagnosable incident classes; teardown limit recorded.
- D6 cache keys shared across legs, no `matrix` in keys.
- D7 rotating job does not get retry/summary (same follow-up bd).
- D8 wrapper `--json` stderr streams live; stdout JSONL contract preserved via drain-to-stderr.
- D9 scope extensions (spec delta, report-body + test, json field, shape test + ci.yml step) blessed with this change; ci.yml placement is the `quality` job.

## Spec impact

`specs/assurance-tooling/spec.md` delta: MODIFIED Requirement 1 (synopsis gains `[--features LIST]`; forwarding/composition/empty-rejection behavior; live-stderr contract; unit-test pinning extended). Requirement 2 (scope pinning) untouched — the toml and its 3 globs are unchanged. `openspec validate` must stay clean with the delta.
