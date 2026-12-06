# Tasks: assurance-followups

Single-phase slice (design.md has no `## Phases` section). Spec artifacts were blessed at `sha256:fdb74558b2fc31d42633122e6568009436512c313d33cca71c61618550f0e5b6` (rounds 1–2 fixed exit-3 evidence semantics, retry evidence ranking, and the D4 mutant identity; verdict BLESS). On-disk design.md additionally carries the round-3 sanctioned post-bless wording fix (the D6 "byte-identical" scoping note) — see `.bless.json` notes_nonblocking; the bless verdict covers the fixed text. Skip-specs is set: no delta specs; the durable contract is the AGENTS.md paragraph from Task 1.6. Environment: `export CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target` (30 G cap) for every cargo invocation.

## xtask mutants wrapper

### Task 1.1: classifier truth table + timeout reporting + `run()` wiring (ATOMIC)

The classifier change is one dispatch on purpose: `run()` calls `classify_exit`, so the signature change, the evidence reader, the timeout helpers, and the call-site migration must land together — any prefix state would not compile.

**Files:**
- `scripts/xtask/src/mutants.rs` (modified)

**Steps:**
1. Add `enum ExitClass { AllCaught, Survivors, CompletedWithTimeouts }` and `struct OutcomesEvidence { finalized: bool, timed_out: usize }` (private, `#[derive(Debug, PartialEq, Eq)]`) above `classify_exit`.
2. Rewrite `classify_exit` to signature `fn classify_exit(code: Option<i32>, evidence: Option<OutcomesEvidence>) -> Result<ExitClass, String>`, implementing design.md D1's truth table exactly: `Some(0)` + `None` → `AllCaught` (zero-mutant no-op); `Some(0)` + finalized → `AllCaught`; `Some(0)` + partial (`finalized: false`) → Err containing "did not complete"; `Some(2)` + finalized → `Survivors`; `Some(2)` + `None` or partial → Err "did not complete"; `Some(3)` + finalized with `timed_out >= 1` → `CompletedWithTimeouts`; `Some(3)` + finalized with `timed_out == 0` → Err containing "contradictory"; `Some(3)` + `None` or partial → Err "did not complete"; `Some(1|4|5|6|70)` → Err "operational" (evidence ignored); `None` → Err "signal"; other codes → Err "operational" + "unknown". Update the function's pinned-table doc comment: 0 = all caught (or no-op), 2 = survivors, 3 = timeout occurred — partial success ONLY with finalized outcomes naming ≥1 timed-out mutant; everything else is did-not-complete or operational failure.
3. Add `fn outcomes_evidence(bytes: &[u8]) -> Result<OutcomesEvidence, String>`: parse JSON (serde_json, reuse the existing error style — malformed → Err containing "malformed"), read root `end_time` (`finalized` = present and non-null), count entries with `.summary == "Timeout"` and a `scenario.Mutant` object (`timed_out`); keep the existing schema-drift error wording for shape violations ("outcomes schema drift: ...").
4. Add `fn read_outcomes_evidence(path: &Path) -> Result<Option<OutcomesEvidence>, String>`: read the path — on `io::ErrorKind::NotFound` return `Ok(None)` (and ONLY NotFound; any other read error returns `Err` containing "failed to read" and "operational"), otherwise parse the bytes with `outcomes_evidence` and return `Ok(Some(..))`.
5. Add `struct TimeoutRef { file: String, function: Option<String>, mutation: String }` and `fn timeout_entries(outcomes_json: &[u8]) -> Result<Vec<TimeoutRef>, String>` mirroring `survivor_lines`: entries with `.summary == "Timeout"` and `scenario.Mutant`; `function` from `/function/function_name` (nullable); a Timeout entry without `scenario.Mutant` → Err containing "schema drift" and "scenario.Mutant" (loud, never skipped).
6. Add `fn timeout_summary_line(entries: &[TimeoutRef]) -> Option<String>`: `None` for empty; otherwise exactly `"mutants: run completed with N timed-out mutant(s): <file> <function-or-'?'> <mutation>[; <file> <function-or-'?'> <mutation>...]"` — one line, `; `-joined, N = entries.len().
7. Rewire `run()`'s post-exit block: for exit codes `{0, 2, 3}` in BOTH modes call `read_outcomes_evidence` on `target_dir(root)/mutants.out/outcomes.json` and pass its result as `evidence` (an Err propagates — schema drift and non-NotFound read failures stay operational); other codes pass `evidence: None` (ignored by the classifier). Match on the `ExitClass`: `AllCaught` → Ok; `Survivors` → print survivor JSONL in json mode (unchanged stdout contract); `CompletedWithTimeouts` → print survivor JSONL in json mode AND `eprintln!` the `timeout_summary_line` in BOTH modes. A json-mode zero-mutant no-op (`Some(0)`, `None`) prints nothing and exits 0. Update `run`'s doc comment (classification classes, stderr summary line, both-modes outcomes read). Reconciliation note: `timeout_entries` implements D2's `timeout_lines` PARSING; the JSONL rendering stays internal (timeout JSONL is never printed to stdout in any mode — the stderr summary line is the sole timeout surface, per D2's wiring paragraph and the untouched stdout-ownership contract).

**Tests:** (write first in `mod tests`; the old `classify_exit_maps_classes` test pins the OLD semantics — replace it with the truth-table test in the same edit)
- `classify_exit_truth_table`
  - setup: build the D1 matrix as `(code, evidence, expectation)` rows: `(Some(0), None, Ok(AllCaught))`, `(Some(0), Some(partial), Err("did not complete"))`, `(Some(0), Some(finalized), Ok(AllCaught))`, `(Some(2), Some(finalized), Ok(Survivors))`, `(Some(2), None, Err("did not complete"))`, `(Some(2), Some(partial), Err("did not complete"))`, `(Some(3), Some(finalized+1), Ok(CompletedWithTimeouts))`, `(Some(3), Some(finalized+0), Err("contradictory"))`, `(Some(3), None, Err("did not complete"))`, `(Some(3), Some(partial), Err("did not complete"))`, `(Some(1|4|5|6|70), _both_, Err("operational"))`, `(None, _, Err("signal"))`, `(Some(101), _, Err("operational"))`
  - action: iterate every row through `classify_exit`
  - assert: each row matches; error rows additionally contain their named keyword
- `outcomes_evidence_finalization_and_count`
  - setup: fixture `{"outcomes":[{"summary":"Timeout","scenario":{"Mutant":{"file":"f.rs","name":"m"}}}],"end_time":"2026-12-06T00:00:00Z"}` and a second fixture with `"end_time": null`
  - action: `outcomes_evidence` on both
  - assert: finalized=true/timed_out=1 vs finalized=false/timed_out=1
- `outcomes_evidence_rejects_malformed_and_drift`
  - setup: `b"not json"`; and a Timeout entry whose `scenario` lacks `Mutant`
  - action: `outcomes_evidence` → `unwrap_err()` (allow-unwrap comment, file idiom)
  - assert: first contains "malformed"; second contains "schema drift"
- `read_outcomes_evidence_missing_vs_malformed_vs_unreadable`
  - setup: a temp dir with NO outcomes file; a second path holding `b"not json"`; a third path pointing AT a directory (e.g. the temp dir itself — reading a directory fails with an io error that is not NotFound)
  - action: `read_outcomes_evidence` on all three paths
  - assert: missing → `Ok(None)`; malformed → `Err` containing "malformed"; directory → `Err` containing "operational" and NOT containing "did not complete" (non-NotFound is never the no-op shape)
- `timeout_entries_renders_and_rejects_drift`
  - setup: fixture mixing Caught/Missed/Timeout entries with `scenario.Mutant` (file+function set, function missing → None), and a Timeout entry with `scenario: {"Baseline":{...}}`
  - action: `timeout_entries` on the first fixture → unwrap; on the second → `unwrap_err()` (allow-unwrap idiom)
  - assert: first returns exactly the Timeout entries in order with correct file/function/mutation (null function preserved); second err contains "schema drift" and "scenario.Mutant"
- `timeout_summary_line_names_mutants`
  - setup: two `TimeoutRef` entries
  - action: `timeout_summary_line(&entries)`
  - assert: `Some("mutants: run completed with 2 timed-out mutant(s): a.rs f1 m1; b.rs ? m2")` (exact string; null function renders as `?`)
- `timeout_summary_line_empty_is_none`
  - setup: empty slice
  - action: `timeout_summary_line(&[])`
  - assert: `None`
- `mixed_missed_and_timeout_both_reported`
  - setup: one outcomes fixture with 1 MissedMutant + 1 Timeout + finalized end_time
  - action: `survivor_lines` + `timeout_entries` + `timeout_summary_line` on the same bytes
  - assert: survivor_lines yields the missed entry, timeout_summary_line yields `Some(... 1 timed-out mutant(s): ...)` — the D2 mixed-run contract
  - command: `CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target cargo test -p xtask`
  - expected: the whole suite FAILS to compile until steps 1–7 land (signature change is the red state), then exits 0

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target cargo test -p xtask` exits 0 (new + all existing tests; `classify_exit_maps_classes` is gone, replaced by `classify_exit_truth_table`).
- `CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo fmt --check` exits 0 on the touched file.
- No new `unwrap()` outside tests (`cargo xtask lint-unwrap` exits 0).
- The stdout contract is untouched: `--json` stdout carries only wrapper JSONL (code-review check on the diff; the summary line goes through `eprintln!`).
- Design D1 rows all covered by `classify_exit_truth_table`; D2 satisfied (summary line names every timed-out mutant with file/function/mutation).

- [x] 1.1

## camel-dsl kill test + equivalent-mutant allowlist

### Task 1.2: kill `route_ast.rs:357` and record the `:111`/`:118` equivalents

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified — test module ONLY, `#[cfg(test)] mod tests`)
- `.cargo/mutants-equivalents.toml` (new)

**Steps:**
1. In the `mod tests` block, next to `schema_set_body_data_restricts_literal_branch`, add `#[cfg(feature = "schema")] #[test] fn schema_permission_value_source_oneof_exactly_one_of()`: generate `serde_json::to_value(schemars::schema_for!(RouteDslPermissionValueSource))`; assert `pointer("/oneOf")` is an array of exactly 3; for i in 0..3 assert branch i's `required` array is exactly `["literal"]`, `["header"]`, `["property"]` respectively, and branch i's two sibling properties each have `"type": "null"`. No production code changes — the transform at `:357` stays untouched.
2. Prove kill power WITHOUT a mutation run: temporarily empty the transform body (make `permission_value_source_oneof` a no-op), re-run the test, observe the `/oneOf` assertion FAIL, then revert the temporary edit (the committed file is unmutated). Record the observed failure in the task report.
3. Create `.cargo/mutants-equivalents.toml`:
   ```toml
   # Equivalent-mutant triage record (bd rc-wnw98, mission 685).
   # NOT an exclusion list: cargo-mutants never reads this file, no --exclude
   # is derived from it, and the mutants below keep running and stay
   # reportable in every run. An entry without a concrete equivalence
   # argument is a review-rejection.
   [[equivalent]]
   file = "crates/camel-dsl/src/route_ast.rs"
   line = 111
   function = "visit_unit"
   mutation = "replace the `BTreeMap::new()` call with `Default::default()`"
   argument = "`BTreeMap::new()` and `Default::default()` construct the identical empty map (std implements Default for BTreeMap as new()); the visitor's Value is BTreeMap<String, String>, so no input can distinguish the mutant — equivalent, not uncovered."
   [[equivalent]]
   file = "crates/camel-dsl/src/route_ast.rs"
   line = 118
   function = "visit_none"
   mutation = "replace the `BTreeMap::new()` call with `Default::default()`"
   argument = "same as :111 — both forms build the same empty BTreeMap; behavior is identical for every input."
   ```

**Tests:** (executable spec)
- `schema_permission_value_source_oneof_exactly_one_of`
  - setup: the crate compiles under `--features schema`
  - action: run the test from step 1
  - assert: all assertions pass on unmutated code; AND step 2's temporary no-op transform makes it fail on `/oneOf` (kill power evidence)
  - command: `CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target cargo test -p camel-dsl --features schema schema_permission_value_source_oneof_exactly_one_of`
  - expected: PASS on unmutated code (the red state is step 2's temporary local edit, reverted before commit)

**Acceptance:**
- The test passes under `--features schema`; step 2's kill-power observation is recorded (red under the emptied transform).
- `git diff` hunks on `crates/camel-dsl/src/route_ast.rs` lie inside the `#[cfg(test)] mod tests` block only — the step-2 temporary edit is verifiably reverted (no production diff).
- `cargo fmt --check` and `cargo clippy -p camel-dsl --all-targets -- -D warnings` exit 0.
- `.cargo/mutants-equivalents.toml` has exactly two entries, each carrying a concrete `argument`. NO EXECUTABLE exclusion is introduced: no `--exclude`/`--skip` flag in any cargo-mutants invocation, wrapper argv, or config the wrapper passes (the word `--exclude` inside the TOML comment block is explanatory text and allowed).
- The registered lane still runs: `CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target cargo test -p camel-dsl` exits 0 (the new test is feature-gated out there; the lane proves no regression without features).
- `CARGO_TARGET_DIR=/home/shared/tmp/assurance-followups/target cargo clippy -p camel-dsl --all-targets --features schema -- -D warnings` exits 0 (clippy must see the new gated test).
- The cargo-mutants config `.cargo/mutants.toml` is byte-identical (mutant set/profile untouched — mission constraint).

- [x] 1.2

## assurance-monthly workflow

### Task 1.3: job-level baseline retry + rotating evidence parity + shape test

**Files:**
- `.github/workflows/assurance-monthly.yml` (modified)
- `scripts/tests/assurance-workflow-shape-test.sh` (modified)

**Steps:**
1. Add job `mutants-baseline-retry` after `mutants-baseline`, per design D5: `needs: [mutants-baseline-matrix, mutants-baseline]`; `if: always() && needs.mutants-baseline.result == 'failure'`; `runs-on: ubuntu-latest`; `timeout-minutes: 330`; `strategy.fail-fast: false`; `matrix.file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}` (the emitter job stays the ONLY matrix source — no hand copy). Body: copy the `mutants-baseline` leg machinery (checkout, slug step with `if: always()`, toolchain stable, week/mutants caches, install + PATH/version check, rust-cache, build-xtask, run step, Cold-checkout assertion step) verbatim — ALL steps including the cold-checkout guard, for parity with the base job; the run step keeps the exit capture (`| tee target-mutants/run.json || ec=$?` + `exit-code` record + `exit "$ec"`); the summary step heading becomes `## mutants-baseline leg (RETRY): ${MUT_FILE}` (the RETRY marker); upload name `art-mutants-baseline-retry-${{ steps.slug.outputs.slug }}` with the same evidence path list. NO in-step retry loop in either job.
2. Rotating parity per design D7 in `mutants-rotating`: the run step gains stderr capture (`2> >(tee target-mutants/stderr.log >&2)`), the `ec=0 ... || ec=$?` capture, `echo "exit=$ec" > target-mutants/exit-code`, and `exit "$ec"` (replacing the bare `| tee` pipeline); add an `if: always()` summary step `## mutants-rotating leg: <file>` with memory (`free -m`), dmesg OOM grep, stderr tail (50 lines), and the exit record; extend the upload path list with `target-mutants/exit-code` and `target-mutants/stderr.log`. No retry job for rotating (recorded limit).
3. Report job wiring: `needs:` becomes `[fuzz-deep, mutants-baseline, mutants-baseline-retry, mutants-rotating]`; env gains `RETRY_RESULT: ${{ needs.mutants-baseline-retry.result }}`.
4. Extend `assurance-workflow-shape-test.sh` with three checks (reuse the existing helpers; fixed-string `require` + `fail-fast` style, wired into `main`'s checks array):
   - `check_retry_job`: `extract_job mutants-baseline-retry` is non-empty; requires in that job — `needs:` line containing both `mutants-baseline-matrix` and `mutants-baseline`; the gating string `if: always() && needs.mutants-baseline.result == 'failure'`; `fail-fast: false`; the matrix line `file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}`; the marker `leg (RETRY)`; the artifact prefix `art-mutants-baseline-retry-`; and NO `for attempt`/`while` loop (same no-retry-loop rule as `check_exit_record`).
   - `check_rotating_evidence`: in `extract_job mutants-rotating` — `echo "exit=$ec" > target-mutants/exit-code`; `|| ec=$?`; stderr capture `2> >(tee target-mutants/stderr.log`; a `GITHUB_STEP_SUMMARY` step with `if: always()`; upload list contains `target-mutants/exit-code`.
   - `check_report_needs_retry`: the `report:` job block contains `mutants-baseline-retry` in its `needs:` list and `RETRY_RESULT: ${{ needs.mutants-baseline-retry.result }}`.
   Update the header comment's "Recorded limit" note: rotating still uploads evidence presence-only; the retry is job-level, never in-step.

**Tests:** (the shape test IS the test — bash, no YAML parser, fixed strings)
- `check_retry_job` / `check_rotating_evidence` / `check_report_needs_retry`
  - setup: the workflow file from steps 1–3
  - action: `bash scripts/tests/assurance-workflow-shape-test.sh`
  - assert: all checks (old + new) PASS, exit 0
  - command: `bash scripts/tests/assurance-workflow-shape-test.sh`
  - expected: FAIL before steps 1–3 (missing job/strings), PASS after
- `check_exit_record` regression
  - setup: same file
  - action: the existing check still runs
  - assert: still PASS — the base job must NOT contain a retry loop (the in-step ban survives)

**Acceptance:**
- `bash scripts/tests/assurance-workflow-shape-test.sh` exits 0 with the three new checks in the tally.
- The workflow parses as YAML. `python3 -c "import yaml"` has no pyyaml on this machine — use the VERIFIED Nix invocation (recorded working during planning):
  ```
  DRV=$(nix-instantiate --eval -E "with import <nixpkgs> {}; (python3.withPackages (ps: [ps.pyyaml])).drvPath" | tr -d '"')
  OUT=$(nix-store -r "$DRV")
  "$OUT/bin/python3" -c "import yaml; yaml.safe_load(open('.github/workflows/assurance-monthly.yml')); print('YAML OK')"
  ```
  and require the literal `YAML OK` output.
- Matrix single-source: the string `fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file` appears in exactly TWO jobs (baseline + retry), and nowhere is a leg list hand-copied.
- Design D5/D7 satisfied; `.cargo/mutants.toml` and `.github/assurance-monthly.json` untouched.

- [x] 1.3

## assurance report body

### Task 1.4: retry-aware evidence resolution (ranked) + raw retry row

**Files:**
- `scripts/assurance-report-body.sh` (modified)
- `scripts/tests/assurance-report-body-test.sh` (modified)

**Steps:**
1. Replace the flat `art-mutants-baseline-*/` glob (lines ~106–125) with ranked resolution over the expected globs: for each glob, slug = glob with `/`→`-`; candidates `art-mutants-baseline-$slug` (base) and `art-mutants-baseline-retry-$slug` (retry); rank each candidate: 2 = complete (`outcomes.json` present via `find_artifact` AND `exit-code` record content is exactly `exit=0`), 1 = partial outcomes (`outcomes.json` present, record missing or non-zero), 0 = no outcomes; pick the highest rank, retry winning ties WITHIN a rank (design D6). `baseline_legs` = resolved dirs that have `outcomes.json`; the merge (`BASELINE_MERGE_FILTER`) and the per-leg evidence bar loop (lines ~197–210) both use the resolved dir only. A candidate dir whose glob is NOT in `.cargo/mutants.toml`'s `examine_globs` is stale and now ignored — but ONLY when the expected list is known: when `expected_legs` is empty (`.cargo/mutants.toml` missing or unreadable in the artifacts root), FALL BACK to the legacy base-only merge (every `art-mutants-baseline-*/` dir with `outcomes.json` EXCLUDING `*-retry-*` dirs — retry evidence without a leg config must not enter the legacy merge), keep `baseline_gaps=1` (the infra gap stands), and preserve the existing malformed-JSON error path (`jq_q` exit 4). Record both modes in the script comment.
2. Body table: keep `| mutants-baseline | $BASE_RESULT |` (raw), add `| mutants-baseline-retry | $RETRY_RESULT |` (raw, default `unknown`). No "effective result" rewriting — the failed job's conclusion stays visible (design D6). `INFRA_MISSING` logic stays evidence-based on the resolved legs, unchanged.
3. Extend `assurance-report-body-test.sh`: a fixture builder for retry dirs (`make_retry_leg <slug> <with_outcomes: 0|1> <exit_record: 0|1|none>` creating `art-mutants-baseline-retry-<slug>/`), and these scenarios in the runner:
   - `retry_complementary_success` (TWO legs, distinct survivors per variant): leg A base complete (`exit=0`, survivor `A-base`), retry partial (`exit=1`, survivor `A-retry`); leg B base partial (`exit=1`, survivor `B-base`), retry complete (`exit=0`, survivor `B-retry`) → resolved: A=base (rank 2 beats 1), B=retry (2 beats 1); body has NO `PARTIAL baseline leg` line, `INFRA_MISSING` does not contain `baseline`, and the survivor marker block contains EXACTLY `A-base` and `B-retry` (the ranks, not recency, decided both legs).
   - `retry_tie_goes_to_retry`: base and retry BOTH complete for one leg but with DIFFERENT survivor names (`T-base` vs `T-retry`) → the merged marker block contains `T-retry` and NOT `T-base` (equal rank → retry wins; distinct survivors prove which dir was merged).
   - `retry_stderr_only_keeps_partial`: base leg `outcomes.json` + `exit=1`, retry dir with ONLY `stderr.log` (no outcomes) → resolved = BASE (rank 1 > 0); body contains `PARTIAL baseline leg`; `INFRA_MISSING` contains `baseline` (the D6 never-MISSING-when-outcomes-exist case).
   - `retry_unrecovered`: base `exit=1` + retry `exit=1` (both with outcomes) → `PARTIAL baseline leg` present, `INFRA_MISSING` contains `baseline`.
   - `retry_no_config_falls_back_to_legacy`: artifacts root WITHOUT `.cargo/mutants.toml`, one base dir with outcomes + `exit=1`, one matching `*-retry-*` dir with outcomes → body merges ONLY the base dir's survivors (no retry entries), keeps the baseline gap (baseline line in `INFRA_MISSING`), and does NOT abort (the malformed-JSON exit-4 path stays reachable via the existing scenarios).
   - `retry_table_row`: with `RETRY_RESULT=failure` env, body contains the literal row `| mutants-baseline-retry | failure |` and the `| mutants-baseline | failure |` row unchanged.
   - regression: every PRE-EXISTING scenario (no retry dirs present) must keep passing unchanged — the suite's green run is the proof.

**Tests:** (executable specs above; bash scenario battery)
- command: `bash scripts/tests/assurance-report-body-test.sh`
- expected: FAIL before steps 1–2 (new scenarios red), PASS after; pre-existing scenarios green throughout.

**Acceptance:**
- `bash scripts/tests/assurance-report-body-test.sh` exits 0 with the new scenarios in its tally.
- `bash -n scripts/assurance-report-body.sh` exits 0 (syntax).
- Design D6 satisfied: complete > partial > none, retry ties within rank; raw results visible; INFRA_MISSING evidence-based only.

- [x] 1.4

## docs contract

### Task 1.5: AGENTS.md mutants-harness paragraph

**Files:**
- `AGENTS.md` (modified)

**Steps:**
1. Add a `## MUTANTS HARNESS (INFORMATIONAL)` section after `## COMPONENT LANES` (before `## NEW-CODE-ONLY STYLE NORMS`), English, short sentences (ASD-STE100 style), covering design D8: (a) cargo-mutants is informational — never a gate, no threshold; (b) the xtask wrapper (scripts/xtask/src/mutants.rs, pinned 27.1.0) classifies: all-caught → exit 0; survivors → exit 0 + survivor JSONL; completed-with-timeouts (exit 3 with FINALIZED outcomes naming ≥1 timed-out mutant) → exit 0 + a stderr line naming each timed-out mutant (file, function, mutation); did-not-complete or operational → exit non-zero — a run without finalized outcomes is never a success; (c) equivalent mutants are recorded in `.cargo/mutants-equivalents.toml` with file, line, function, and the equivalence argument — an argument-less entry is a review-rejection, and no `--exclude` is derived from it; (d) assurance-monthly retries a failed `mutants-baseline` matrix once at JOB level (`mutants-baseline-retry`: gated on `needs.mutants-baseline.result == 'failure'`, same emitted matrix, `(RETRY)` summary marker + retry-suffixed artifacts); in-step retry loops stay banned; (e) `mutants-rotating` records the exit code and leg summary; it does not retry.

**Tests:** (docs task — anchors only)
- setup: the edited AGENTS.md
- action: `grep -Fq "## MUTANTS HARNESS (INFORMATIONAL)" AGENTS.md && grep -Fq "mutants-equivalents.toml" AGENTS.md && grep -Fq "mutants-baseline-retry" AGENTS.md`
- assert: exit 0 (all three anchors present)

**Acceptance:**
- All three grep anchors exit 0.
- The paragraph contains no gate/threshold language that contradicts the assurance-tooling spec (reviewer check).
- No other AGENTS.md section is modified.

- [x] 1.5
