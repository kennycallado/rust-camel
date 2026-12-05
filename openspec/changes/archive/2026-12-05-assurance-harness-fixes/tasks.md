# Tasks: assurance-harness-fixes

Single-phase slice (design.md has no `## Phases` section). Spec artifacts were blessed at `sha256:ef2a5e635c19291c3335e122c88a504f4e2c9a720b0943f3615a16157ff793e2`; the D4 exit-capture wording (`|| ec=$?` errexit-safe shape) and §Fix 2 alignment were authorized at plan-bless; the aligned spec-artifact hash is `sha256:5e834b48af6cb57bca4c772b818de1b95428a0709e3cdc20773c9aa20a9ddb57` (computed by bless-hash over `.openspec.yaml + proposal.md + design.md + specs/`).

## xtask mutants wrapper

### Task 1.1: `--features` passthrough on the mutants wrapper

**Files:**
- `scripts/xtask/src/mutants.rs` (modified)
- `scripts/xtask/src/main.rs` (modified)

**Steps:**
1. In `main.rs` `Commands::Mutants` (line ~330), add `#[arg(long)] features: Option<String>` with doc comment "Space or comma separated feature list forwarded to cargo-mutants"; thread it into `mutants::MutantsArgs { file, diff, json, features }` at the dispatch site (~line 1169).
2. In `mutants.rs`, add `pub(crate) features: Option<String>` to `MutantsArgs` (keep `#[derive(Default)]`).
3. In `mutants_argv` (`:65`): before building `argv`, if `args.features` is `Some` and `args.features.trim().is_empty()`, return `Err("usage: --features value is empty — a dropped feature flag silently disables the requested features".to_string())`. Otherwise, when `Some`, append `argv.push("--features")` and `argv.push(list.trim().to_string())` (verbatim after trim; no reordering, no dedup). Placement: after the existing selector block, before `Ok(argv)`.
4. Keep the existing `--file`/`--diff` mutual-exclusion rule untouched — features is orthogonal to both selectors (design D1).

**Tests:** (write these in `mutants.rs` `mod tests` first; `cargo test -p xtask` must fail on 1.1 before the implementation, pass after)
- `mutants_argv_passes_features_through`
  - setup: `MutantsArgs { file: Some("crates/camel-dsl/src/route_ast.rs".into()), features: Some("schema".into()), ..Default::default() }`
  - action: `mutants_argv(Path::new("/wt"), &args)`
  - assert: argv contains `"--features"` and `"schema"` AND contains `"--no-config"`, `"--file"`, `"crates/camel-dsl/src/route_ast.rs"` simultaneously (composition pinned), and `--output`/`/wt/target-mutants` unchanged.
- `mutants_argv_omits_features_when_unset`
  - setup: `MutantsArgs::default()`
  - action: `mutants_argv(Path::new("/wt"), &args)`
  - assert: argv contains NO `"--features"` entry.
- `mutants_argv_rejects_empty_features`
  - setup: `MutantsArgs { features: Some("   ".into()), ..Default::default() }` and a second case `Some("".into())`
  - action: `mutants_argv(Path::new("/wt"), &args)` → `unwrap_err()` (allow-unwrap comment, matching the file's test idiom)
  - assert: err contains "usage" and "empty"; no panic, no spawn.
- `mutants_argv_features_compose_with_diff`
  - setup: `MutantsArgs { diff: true, features: Some("schema".into()), ..Default::default() }`
  - action: `mutants_argv(Path::new("/wt"), &args)`
  - assert: argv contains `"--features"`, `"schema"`, `"--in-diff"`; contains NO `"--file"`.
  - command: `cargo test -p xtask`
  - expected: FAIL before step 3 (field missing → compile error is the red state), PASS after.

**Acceptance:**
- `cargo test -p xtask` exits 0 (new + all existing tests).
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-unwrap` exits 0 (no new `unwrap()` in non-test code).
- `cargo fmt --check` exits 0 for the two touched files.
- Spec scenarios owned: "Features are forwarded verbatim and compose with the selector", "An empty features value is rejected loudly".

- [x] 1.1

### Task 1.2: live stderr in `--json` mode (stdout relay helper)

**Files:**
- `scripts/xtask/src/mutants.rs` (modified)

**Steps:**
1. Add a relay helper: `fn relay_child_stdout<R: std::io::Read, W: std::io::Write>(reader: R, sink: &mut W) -> std::io::Result<()>` that streams the reader's bytes to the sink via `String::from_utf8_lossy` chunks (lossy conversion, line-agnostic drain — bytes must not be dropped or reordered).
2. Rewrite the `args.json` branch of `run` (`:256-281`): replace `command.output()` with `command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::inherit()).spawn()`; drain the child's stdout live with `relay_child_stdout` into `io::stderr()`; obtain the status with `child.wait()`; keep `classify_exit(exit_code)` and the JSONL printing after it untouched. The non-json branch stays on `command.status()`.
3. Extract the piped stdout with let-else (ADR-0091 — no production `unwrap()`): `let Some(mut stdout) = child.stdout.take() else { return Err("internal: child stdout was set to Stdio::piped above".to_string()); };`. `stderr(Stdio::inherit())` itself is a code-review property (not unit-assertable on stable — reviewer checks it by reading the diff).
4. Preserve the stdout-ownership contract: wrapper stdout carries only wrapper JSONL; child output (stdout drained, stderr inherited) goes to stderr. Update the doc comment on `run` (the "STDOUT OWNERSHIP" paragraph) to describe streaming instead of buffering.

**Tests:** (write first; fails to compile before step 1 = red)
- `json_mode_relay_preserves_bytes` (spec scenario "JSON mode relays child stdout without dropping bytes")
  - setup: source bytes `b"line one\nline two\n\xFFpartial"` (two complete lines, one invalid UTF-8 sequence `0xFF`, unterminated final line `partial`); sink `let mut sink = Vec::new();`
  - action: `relay_child_stdout(&source[..], &mut sink)`
  - assert: returns `Ok(())`; byte-exact equality per the spec THEN — bind first, compare bytes: `let expected = String::from_utf8_lossy(&source); assert_eq!(sink, expected.as_bytes());` (a raw `io::copy` MUST fail this oracle: the sink would keep the raw `0xFF` byte instead of the lossy replacement).
  - command: `cargo test -p xtask`
  - expected: FAIL (helper missing) → PASS.

**Acceptance:**
- `cargo test -p xtask` exits 0; `cargo clippy -p xtask --all-targets -- -D warnings` exits 0; `cargo xtask lint-unwrap` exits 0.
- Spec scenarios owned: "JSON mode relays child stdout without dropping bytes"; the unit-test scenario's relay clause.

- [x] 1.2

## assurance workflow

### Task 1.3: rotating features from the window config

**Files:**
- `.github/assurance-monthly.json` (modified)
- `.github/workflows/assurance-monthly.yml` (modified)

**Steps:**
1. In `.github/assurance-monthly.json`, add `"mutants_rotating_features": "schema"` directly after `"mutants_rotating_file"`.
2. In the `mutants-rotating` job's `pick-file` step, after the existing `file=` output, add: `features=$(jq -r '.mutants_rotating_features // ""' .github/assurance-monthly.json)`, then `echo "features=$features" >> "$GITHUB_OUTPUT"` and the drift guard `test -n "$features"` (same config-drift-is-infra-error philosophy as the file check above it: an absent or emptied key must fail the job loudly, never silently drop the flag — that silence is exactly the rc-tb4yn failure mode).
3. In the "Rotating run" step, build the wrapper invocation with the feature flag only when non-empty — never a bare `--features`, never a silently dropped flag. Pass the file and features via `env:` (not inline `${{ }}` interpolation):
   ```yaml
   - name: Rotating run (${{ steps.pick-file.outputs.file }})
     env:
       ROT_FILE: ${{ steps.pick-file.outputs.file }}
       ROT_FEATURES: ${{ steps.pick-file.outputs.features }}
     run: |
       set -o pipefail
       cd "$RUNNER_TEMP/mut-wt"
       mkdir -p target-mutants
       args=(--file "$ROT_FILE" --json)
       # Features come from the window config (.github/assurance-monthly.json).
       # The workflow_dispatch rotating_file input overrides the FILE only;
       # to change features, edit the json — one source of truth (design D2).
       if [ -n "$ROT_FEATURES" ]; then
         args=(--features "$ROT_FEATURES" "${args[@]}")
       fi
       "$RUNNER_TEMP/xtask-build/debug/xtask" mutants "${args[@]}" \
         | tee target-mutants/run.json
   ```
4. Update the workflow header comment (rotation paragraph) to note that a window carries `mutants_rotating_features` and it rotates with the file (keep it to one added line — do not duplicate the existing anti-obstruction text).

**Tests:** shape assertions for this behavior are owned by Task 1.6 (`scripts/tests/assurance-workflow-shape-test.sh`, static greps — the shape test asserts the `if [ -n "$ROT_FEATURES" ]` guard, the `args=(--features "$ROT_FEATURES" "${args[@]}")` line, the `test -n "$features"` drift guard, and that no unconditional `--features` appears on an `xtask" mutants` invocation line); this task's verification is the json parse check (Task 1.7).

**Acceptance:**
- The json parses (Task 1.7); the shape test's Task-1.3 assertions pass.
- The static shape pins above hold with `ROT_FEATURES` guard present and no unconditional flag line.

- [x] 1.3

### Task 1.4: baseline matrix split with per-leg evidence and summary

**Files:**
- `.github/workflows/assurance-monthly.yml` (modified)

**Steps:**
1. Add job `mutants-baseline-matrix` (runs-on ubuntu-latest, `timeout-minutes: 5`) with a job-level `outputs:` mapping — GitHub's `needs` context exposes ONLY job-declared outputs, never a dependency's step outputs, so without this mapping `fromJSON("")` yields an empty matrix and the baseline silently runs zero legs:
   ```yaml
   mutants-baseline-matrix:
     runs-on: ubuntu-latest
     timeout-minutes: 5
     outputs:
       matrix: ${{ steps.emit.outputs.matrix }}
     steps:
       - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
       - id: emit
         name: Emit baseline matrix from .cargo/mutants.toml
         run: >-
           python3 -c "import tomllib,json; globs=tomllib.load(open('.cargo/mutants.toml','rb'))['examine_globs'];
           print('matrix='+json.dumps({'file': globs}))" >> "$GITHUB_OUTPUT"
   ```
   Single source of truth: the toml (design D3; `mutants_baseline_globs_pinned` stays the ratchet).
2. Convert `mutants-baseline` into a matrix job: `needs: mutants-baseline-matrix`, `strategy: fail-fast: false`, `matrix: file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}` (job-level output path — NOT `.outputs.emit.outputs`). Keep `timeout-minutes: 330`. All cache steps keep their existing keys (shared across legs — design D6).
3. In "Build xtask" and the run steps, pass the file via `env: MUT_FILE: ${{ matrix.file }}` (no inline `${{ matrix.* }}` inside `run:`).
4. Replace "Baseline run (3-file .cargo/mutants.toml scope)" with a per-leg step:
   ```yaml
   - name: Baseline run (${{ matrix.file }})
     env:
       MUT_FILE: ${{ matrix.file }}
     run: |
       set -o pipefail
       cd "$RUNNER_TEMP/mut-wt"
       mkdir -p target-mutants
       # Per-file leg (bd rc-adxy9): a kill loses one file, not the month.
       # The wrapper streams child stderr live (json mode), so a mid-run
       # death leaves a diagnostic in this step log. No automatic retry:
       # the observed incident was a runner teardown (follow-up bd).
       ec=0
       "$RUNNER_TEMP/xtask-build/debug/xtask" mutants --file "$MUT_FILE" --json \
         2> >(tee target-mutants/stderr.log >&2) \
         | tee target-mutants/run.json || ec=$?
       echo "exit=$ec" > target-mutants/exit-code
       cat target-mutants/exit-code
       exit "$ec"
   ```
   (`ec=$?` after the pipeline captures the xtask exit under pipefail — the pinned capture shape, errexit-safe under `bash -e {0}`. `exit-code` is written on every path including failure, then the step fails.)
5. Add the slug step immediately AFTER `actions/checkout` with `if: always()` (a failed run step must not skip slug computation — otherwise failed legs upload under an empty name and the second one 409s against upload-artifact's immutable names):
   ```yaml
   - id: slug
     name: Leg slug (always runs, so a failed leg keeps its evidence)
     if: always()
     env:
       MUT_FILE: ${{ matrix.file }}
     run: echo "slug=${MUT_FILE//\//-}" >> "$GITHUB_OUTPUT"
   ```
6. Add an `if: always()` summary step after the run step:
   ```yaml
   - name: Leg summary (memory + stderr tail, rc-adxy9)
     if: always()
     run: |
       set -o pipefail
       {
         echo "## mutants-baseline leg: ${MUT_FILE}"
         echo '- runner memory at summary time:'
         free -m || true
         echo '- OOM / kill traces (dmesg):'
         (sudo dmesg 2>/dev/null | grep -iE 'out of memory|oom-kill|killed process' | tail -20) || true
         echo '- stderr tail (last 50 lines):'
         tail -50 "$RUNNER_TEMP/mut-wt/target-mutants/stderr.log" 2>/dev/null || true
         echo '- exit record:'
         cat "$RUNNER_TEMP/mut-wt/target-mutants/exit-code" 2>/dev/null || echo '  exit=unknown'
       } >> "$GITHUB_STEP_SUMMARY"
     env:
       MUT_FILE: ${{ matrix.file }}
   ```
7. Update "Upload baseline evidence": `name: art-mutants-baseline-${{ steps.slug.outputs.slug }}` and add `target-mutants/stderr.log` and `target-mutants/exit-code` to the path list. Keep `if-no-files-found: error` and `retention-days: 90`. Artifact-layout fact (for Task 1.5's fixtures): the upload path list's least common ancestor is `target-mutants/` itself, so the artifact root holds `mutants.out/outcomes.json`, `run.json`, `stderr.log`, `exit-code` directly.
8. Leave the anti-obstruction header comment intact; adjust the rotation paragraph only as required by Task 1.3 step 4.

**Tests:** shape assertions owned by Task 1.6. This task's verification is the YAML parse check (Task 1.7).

**Acceptance:**
- YAML parses; grep confirms the job-level `outputs:` mapping (`matrix: ${{ steps.emit.outputs.matrix }}`), `fromJSON(needs.mutants-baseline-matrix.outputs.matrix)`, `fail-fast: false`, the `if: always()` slug step, `exit-code`, `GITHUB_STEP_SUMMARY`, `art-mutants-baseline-${{ steps.slug.outputs.slug }}`; no `matrix` reference inside any `key:`/`restore-keys:` line or the lines of a `restore-keys: |` block; no `.outputs.emit.outputs` segment anywhere; no retry loop anywhere in the job.
- Spec coverage: the non-spec requirements from design.md Fix 2 (split, per-leg evidence, diagnose, no-retry, shared cache).

- [x] 1.4

### Task 1.5: report body — merge baseline legs, MISSING/PARTIAL per file

**Files:**
- `scripts/tests/assurance-report-body-test.sh` (modified — extend FIRST)
- `scripts/assurance-report-body.sh` (modified)

**Schema fact (probed on pinned cargo-mutants 27.1.0):** the unmutated-baseline outcome entry is `{"scenario":"Baseline","summary":"Success"}` — `scenario` is a STRING, unlike mutant entries where `scenario` is an object. A `select(.scenario.Baseline)` filter crashes jq on real data; the pinned filter below selects on the string.

**Steps:**
1. Extend the test harness FIRST (test-first discipline). Add the constants and helpers (fixture layout mirrors production: the artifact root holds `mutants.out/outcomes.json` and the flat evidence files — the upload path list's LCA is `target-mutants/` itself):
   - `LEG_SSRF="crates/camel-api/src/ssrf.rs"`, `LEG_MQTT="crates/components/camel-mqtt/src/config.rs"`, `LEG_JMS="crates/components/camel-jms/src/config.rs"`.
   - `make_baseline_leg root file survivor code` → creates `art-mutants-baseline-${file//\//-}/mutants.out/outcomes.json` containing `{"outcomes":[{"scenario":"Baseline","summary":"Success"},{"summary":"MissedMutant","scenario":{"Mutant":{"name":"$survivor"}}},{"summary":"CaughtMutant","scenario":{"Mutant":{"name":"$file:30: replace 1 with 0"}}},{"summary":"UnviableMutant","scenario":{"Mutant":{"name":"$file:40: replace 2 with 3"}}}]}` plus an `exit-code` file with `exit=<code>`.
   - `make_mutants_toml root <glob-list>` (variadic: one argument per glob) → writes `root/.cargo/mutants.toml` with an `examine_globs` array listing the given files.
   - Migrate `make_baseline_artifact` to the slug-named leg dir (`art-mutants-baseline-crates-camel-api-src-ssrf.rs/`), NO Baseline entry (legacy `tested=4` unchanged), plus `exit-code` = `exit=0`.
2. Legacy literal updates — the COMPLETE enumerated list (any assertion change outside this list is a bug): `t_all_present` `INFRA_MISSING ""` → `"baseline"`; `t_fuzz_missing` `fuzz` → `"baseline fuzz"`; `t_rotation_missing` `rotating` → `"baseline rotating"`; `t_publish_zero_survivors_prev_exists` `""` → `"baseline"`. Fixture paths moving to the slug-named dir: the `make_baseline_artifact` helper, `t_malformed_present_file`, `t_publish_zero_survivors_prev_exists` (each gains/needs the `exit-code` file where the fixture builds a baseline artifact).
3. Add three tests to the `tests` array (bodies per the blessed prototype):
   - `t_baseline_legs_all_present`: toml with all 3 globs; three `make_baseline_leg` legs (code=0, distinct survivors `crates/camel-api/src/ssrf.rs:10: replace a with b`, `crates/components/camel-mqtt/src/config.rs:20: replace x with y`, `crates/components/camel-jms/src/config.rs:30: replace p with q`); rotating + fuzz + config artifacts present. Assert: status 0; baseline counts line exactly `tested=10 caught=3 missed=3 unviable=3` (3 legs × 3 mutants + exactly ONE Baseline entry — the merge dedups, a plain concat would give 12); rotating counts line unchanged `tested=4 caught=1 missed=2 unviable=1`; no MISSING/PARTIAL lines; `assert_markers_exactly` the three distinct survivors; `INFRA_MISSING` = `""`; `OUT_BASE` ends in `/outcomes.json`.
   - `t_baseline_legs_one_missing`: toml with 3 globs, only SSRF+MQTT legs present. Assert: body contains `MISSING baseline leg: crates/components/camel-jms/src/config.rs`; `INFRA_MISSING` = `"baseline"`.
   - `t_baseline_legs_partial`: 3 globs, JMS leg with `exit-code` = `exit=143` and fewer outcomes (no Baseline entry). Assert: body contains `PARTIAL baseline leg: crates/components/camel-jms/src/config.rs (run did not complete)`; the killed leg's observed survivor is still listed (`$LEG_SURV_JMS`); `INFRA_MISSING` = `"baseline"`.
4. In the script, place the leg-resolution block AFTER `is_present()` (it calls it), replacing the `OUT_BASE="$(find_artifact art-mutants-baseline outcomes.json)"` lookup; `OUT_ROT`/`FUZZF` lookups move below it unchanged:
   - Rationale comment: "rc-adxy9: baseline split per file — presence alone lies (a SIGTERM'd run flushes parseable-but-partial outcomes); exit-code=0 is the evidence bar. Legs resolve by NAME under art-mutants-baseline-<slug>/ (slug = glob with '/' -> '-', mirroring the workflow's steps.slug). A missing dir yields an empty list; an empty list is never passed to jq -s (it would read stdin)."
   - Collect legs: `for d in "$ARTIFACTS_ROOT"/art-mutants-baseline-*/; do [[ -d "$d" ]] || continue; out="$(find_artifact "${d#"$ARTIFACTS_ROOT"/}" outcomes.json)"; is_present "$out" && baseline_legs+=("$out"); done` (bash array; `|| true` guard under `set -e` where needed).
   - Merge filter (exact, pinned):
     `BASELINE_MERGE_FILTER='[.[].outcomes[]] as $o | ([$o[] | select(.scenario == "Baseline")] | .[0]) as $b | {outcomes: ([$o[] | select(.scenario != "Baseline")] + (if $b != null then [$b] else [] end))}'`
   - If legs exist: `OUT_BASE="${baseline_legs[0]}"`; validate EVERY leg parses via `jq_q '.' "$f" >/dev/null` (a torn leg stays the jq_q exit-4 real error, naming the first torn file — 3× exposure under the split is a recorded limit); `BASE_DOC="$(mktemp)" || exit 4`; `trap 'rm -f "$BASE_DOC"' EXIT`; `jq -s "$BASELINE_MERGE_FILTER" "${baseline_legs[@]}" > "$BASE_DOC"`. Else `OUT_BASE=""`, `BASE_DOC=""`.
   - Expected legs: `expected_legs="$(python3 -c "import tomllib; print('\n'.join(tomllib.load(open('$ARTIFACTS_ROOT/.cargo/mutants.toml','rb'))['examine_globs']))" 2>/dev/null || true)"` — unreadable toml (or python < 3.11) is non-fatal: empty list, baseline token set because expectations are unverifiable.
   - Body loop: iterate `"baseline:${BASE_DOC}"` and `"rotating:${OUT_ROT}"`. For the baseline pair, when `OUT_BASE` is empty OR `expected_legs` is empty → `baseline_gaps=1`. When the doc is absent and `expected_legs` is non-empty, print `MISSING baseline leg: <glob>` per expected glob. When the doc is present and `expected_legs` is non-empty, per glob resolve `ldir="art-mutants-baseline-${g//\//-}"`, `lout="$(find_artifact "$ldir" outcomes.json)"`, `lrec="$(find_artifact "$ldir" exit-code)"` (find-by-NAME, never flat paths — production nesting per Task 1.4 step 7); `! is_present "$lout"` → `MISSING baseline leg: $g` + `baseline_gaps=1`; `! is_present "$lrec"` or `$(cat "$lrec") != "exit=0"` → `PARTIAL baseline leg: $g (run did not complete)` + `baseline_gaps=1`. Counts/survivors read `$BASE_DOC` so `tested` = mutants + 1.
   - Markers block reads `$BASE_DOC` (format and `.name` rendering unchanged — byte-identity).
   - `INFRA_MISSING`: baseline token set iff `[[ -z "$OUT_BASE" || -n "${baseline_gaps:-}" ]]` (no leg resolved, expectations unverifiable, or any MISSING/PARTIAL); rotating/fuzz clauses unchanged. Grammar stays the space-joined subset of exactly `baseline rotating fuzz`. Rotating evidence stays presence-only (recorded limit — no assertion, by design).

**Tests:** the three fixtures in step 3 ARE the tests; per the blessed prototype: patched tests + patched script = 15/15 green; patched tests + ORIGINAL script = 9 pass / 6 fail (the red state is observable before the script change).
- command: `bash scripts/tests/assurance-report-body-test.sh`
- expected: FAIL (6 scenarios) before the script change, PASS (15/15) after.

**Acceptance:**
- `bash scripts/tests/assurance-report-body-test.sh` exits 0 with zero assertion changes outside the enumerated list.
- `shellcheck scripts/assurance-report-body.sh scripts/tests/assurance-report-body-test.sh` exits 0 (if shellcheck available; else note in park).
- Design D4 and blessed round-2 item 2 fully implemented; no change to the marker byte format.

- [x] 1.5

### Task 1.6: workflow shape test + ci.yml wiring

**Files:**
- `scripts/tests/assurance-workflow-shape-test.sh` (new, mode 100755 like its siblings)
- `.github/workflows/ci.yml` (modified — one step + the scenario-count comment)

**Steps:**
1. Write `scripts/tests/assurance-workflow-shape-test.sh` in the style of `assurance-report-body-test.sh` (bash, `set -euo pipefail`, fail loudly with a named message per violated assertion; file paths HARDCODED like `assurance-report-body-test.sh` does — no env plumbing: `.github/workflows/assurance-monthly.yml`, `.github/workflows/ci.yml`, `.github/assurance-monthly.json` at repo paths). Assertions:
   a. the rotating step reads `mutants_rotating_features` (jq line present), the `test -n "$features"` drift guard exists, `--features` is appended inside the `if [ -n "$ROT_FEATURES" ]` guard, and no unconditional `--features` appears on an `xtask" mutants` invocation line;
   a2. `.github/assurance-monthly.json` parses with jq and contains a non-empty `.mutants_rotating_features` (config drift is caught in the quality job, not silently next month);
   b. the `mutants-baseline-matrix` job declares `outputs:` with `matrix: ${{ steps.emit.outputs.matrix }}`, and `mutants-baseline` has `strategy:` with `fail-fast: false` and `matrix: file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}` — with NO `.outputs.emit.outputs` segment anywhere in the file;
   c. a `mutants-baseline-matrix` job exists and its emitting step references `.cargo/mutants.toml` and `tomllib`;
   d. no `matrix` reference in any `key:` / `restore-keys:` line NOR in the lines belonging to a `restore-keys: |` block (check the block's continuation lines, e.g. assurance-monthly.yml's fuzz-asan restore-keys);
   e. the baseline run step writes `target-mutants/exit-code` via `echo "exit=$ec"` captured from the pipeline (`|| ec=$?` under pipefail) and there is NO retry loop (no `for attempt`, no `while` in the mutants-baseline job);
   f. a `GITHUB_STEP_SUMMARY` step exists with `if: always()` in the mutants-baseline job, and the slug step carries `if: always()`;
   g. rotating evidence upload — no assertion (recorded limit: presence-only, by design).
2. Wire it into ci.yml's `quality` job directly after the `assurance-report-body-test.sh` step (~line 452), same pattern, and update that job's stale scenario-count comment to the new battery count:
   ```yaml
   - name: assurance workflow shape test
     run: bash scripts/tests/assurance-workflow-shape-test.sh
   ```
   Ordering note for the executor: the shape script MAY be written first — it is then red on the un-edited workflow (that is the observable red state for Tasks 1.3/1.4) and turns green when 1.3+1.4 land; alternatively it is written last and the deliberate-break check below supplies the red observation.

**Tests:** the script itself is the test:
- name: `assurance-workflow-shape-test`
  - setup: the edited `assurance-monthly.yml` and `ci.yml` at repo paths
  - action: `bash scripts/tests/assurance-workflow-shape-test.sh`
  - assert: exit 0 with all assertions passing; deliberately break one assertion locally (e.g. temporarily remove `fail-fast: false`) and confirm the script exits non-zero with a named message, then restore.
  - command: `bash scripts/tests/assurance-workflow-shape-test.sh`
  - expected: FAIL before Tasks 1.3/1.4 land, PASS after.

**Acceptance:**
- `bash scripts/tests/assurance-workflow-shape-test.sh` exits 0 (after the deliberate-break check is restored).
- ci.yml edit is one step plus the scenario-count comment update, inside the `quality` job, matching the neighboring pattern; the new test file has mode 100755.
- Local YAML-parser caveat (recorded in the park): no PyYAML/yq/actionlint on this machine — the structural check is the shape test; recommend a post-merge `workflow_dispatch` smoke before the 2027-01-05 schedule.

- [x] 1.6

## Mission-level evidence & follow-ups

### Task 1.7: bd follow-ups + parse checks

**Files:** none (bd + verification only)

**Steps:**
1. From the repo root, create the descoped-retry follow-up: `bd create "assurance-monthly: job-level retry mechanism for killed mutants legs" --description="Design D5 descoped the in-step 143 retry: run 47502439950 job 145619241787 was a runner teardown (if:always() followers skipped), so an in-step loop cannot fire; a wrapper-level child kill surfaces as exit 1. A retry needs a job-level mechanism (second matrix job gated on the first matrix's result). Also covers extending the leg summary/exit-code record to the rotating job (presence-only today)." -t task -p 3 --deps discovered-from:rc-adxy9 --json` — record the returned id for the park.
2. Create the `:357` gap follow-up promised by the proposal: `bd create "mutants: route_ast.rs:357 permission_value_source_oneof is unasserted" --description="The permission_value_source_oneof mutant survives even with --features schema (mission 679 evidence run); it is a genuine test-coverage gap, deliberately NOT tested in assurance-harness-fixes (mission order). Fill from the evidence-run tally." -t task -p 3 --deps discovered-from:rc-tb4yn --json`.
3. Parse checks: `python3 -c "import json; json.load(open('.github/assurance-monthly.json'))" && python3 -c "import tomllib; tomllib.load(open('.cargo/mutants.toml','rb'))"`; no local YAML parser exists (recorded limit — see Task 1.6 acceptance); re-run `openspec validate assurance-harness-fixes --type change --json` and require clean (proposal AC closure).

**Acceptance:**
- Both bd ids returned and recorded; parse checks exit 0; `openspec validate` clean.

- [x] 1.7

### Task 1.8: selector evidence run (caught 5/12 expected)

**Files:** none (evidence run; output recorded to the park)

**Steps:**
1. In THIS worktree (never main), with `CARGO_TARGET_DIR=/home/shared/tmp/assurance-harness-fixes/target` exported: build first `cargo build -p xtask`, then run the PREBUILT binary from the shared target dir: `"/home/shared/tmp/assurance-harness-fixes/target/debug/xtask" mutants --file crates/camel-dsl/src/route_ast.rs --features schema --json > /home/shared/tmp/assurance-harness-fixes/route-ast-schema-outcomes.jsonl 2> /home/shared/tmp/assurance-harness-fixes/route-ast-schema-run.log` (long: budget ~1-2h; run it in the background of the mission session and poll — never detach and end a turn).
2. Tally the JSONL: total survivors, and per-site membership for `route_ast.rs`: `:111`, `:118`, `:357`, `:829`×4, `:833`×4, `:837` (mutant `.name` carries `file:line:col:`).
3. Compare against the blessed expectation: caught = `:829`×4 + `:837` = 5 of 12; still missed = `:833`×4 (uid no-ops) + `:357` (genuine gap) + `:111`/`:118` (equivalent) = 7. Record any deviation verbatim in the park.
4. The run's scratch tree is `<worktree>/target-mutants/` (the wrapper forces its own target dir regardless of `CARGO_TARGET_DIR`) — delete it after extraction if disk pressure requires; the shared dir cap stays 30 G.

**Acceptance:**
- Evidence files exist under `/home/shared/tmp/assurance-harness-fixes/`; the park carries the tally (caught/missed per site) and the explicit `:357`-still-missed statement.

- [x] 1.8
