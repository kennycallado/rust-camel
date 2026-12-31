#!/usr/bin/env bash
# shellcheck shell=bash
#
# assurance-workflow-shape-test.sh — static shape lint for the monthly
# assurance harness: rotating-file features (Task 1.3) and the per-file
# baseline matrix (Task 1.4) of change assurance-harness-fixes.
#
# No YAML parser, no network: the workflow shape is grepped as text so a
# refactor cannot silently drop the rotating-feature guard, the job-level
# matrix wiring, the shared cache keys or the exit-code record. Paths are
# the repo paths (the script cd's to the repo root, like its siblings).
#
# Usage: bash scripts/tests/assurance-workflow-shape-test.sh
#
# Recorded limit (by design): the rotating evidence upload is presence-only —
# these checks assert the evidence record and/or capture exist, never what the
# files contain. The baseline retry is job-level (a second matrix job, design
# D5), never an in-step loop; check_exit_record and check_retry_job both ban
# the loop, so the retry can only ever be the whole job.

set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."

WORKFLOW=".github/workflows/assurance-monthly.yml"
CI_WORKFLOW=".github/workflows/ci.yml"
CONFIG=".github/assurance-monthly.json"

PASSED=0
FAILED=0
# Named assertion of the check currently running; set by each check function.
ASSERTION=""

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# fail <assertion> <detail>: named failure with the tally, then exit 1.
# Fail fast: once the shape is broken, later assertions only add noise.
fail() {
  FAILED=$((FAILED + 1))
  printf 'FAIL: %s — %s\n' "$1" "$2" >&2
  printf '%d passed, %d failed\n' "$PASSED" "$FAILED"
  exit 1
}

# require <assertion> <detail> <fixed-string> <file>
require() {
  if ! grep -Fq -- "$3" "$4"; then
    fail "$1" "$2"
  fi
}

# ---------------------------------------------------------------------------
# Extraction helpers
# ---------------------------------------------------------------------------

# extract_job <file> <job-key> <out>: the job block from `  <job>:` up to the
# next 2-space job key.
extract_job() {
  awk -v job="$2" '
    $0 ~ ("^  " job ":$") { inside = 1 }
    inside && $0 !~ ("^  " job ":$") && $0 ~ /^  [A-Za-z0-9_-]+:$/ { exit }
    inside { print }
  ' "$1" >"$3"
}

# split_steps <section-file> <out-dir>: one file per `      - ` step.
split_steps() {
  mkdir -p "$2"
  awk -v dir="$2" '
    /^      - / {
      if (n++) close(file)
      file = sprintf("%s/step-%02d", dir, n)
      print > file
      next
    }
    n { print >> file }
  ' "$1"
}

# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------

# a. rotating features: read from the window config, guarded, appended through
#    the args array (a literal flag would be config drift).
check_rotating_features_guard() {
  ASSERTION="rotating features guard"
  require "$ASSERTION" \
    "workflow does not read mutants_rotating_features from the window config (jq read line)" \
    "jq -r '.mutants_rotating_features" "$WORKFLOW"
  require "$ASSERTION" \
    'missing drift guard (test -n "$features"): an absent/emptied key must fail the job' \
    'test -n "$features"' "$WORKFLOW"
  require "$ASSERTION" \
    'missing non-empty guard: if [ -n "$ROT_FEATURES" ]' \
    'if [ -n "$ROT_FEATURES" ]' "$WORKFLOW"
  require "$ASSERTION" \
    "features are not appended through the args array" \
    'args=(--features "$ROT_FEATURES" "${args[@]}")' "$WORKFLOW"
}

check_rotating_features_no_literal() {
  ASSERTION="rotating features unconditional flag"
  local offenders
  offenders="$(grep -nE 'mutants.*--features' "$WORKFLOW" |
    grep -vF 'args=(--features' || true)"
  if [[ -n "$offenders" ]]; then
    fail "$ASSERTION" \
      "a mutants invocation carries a literal --features (must ride the args array): ${offenders//$'\n'/ | }"
  fi
}

# a2. config drift is caught in the quality job, not silently next month.
check_config_field() {
  ASSERTION="json config"
  if ! command -v jq >/dev/null 2>&1; then
    fail "$ASSERTION" "jq not on PATH; cannot validate $CONFIG"
  fi
  if ! jq -e '.mutants_rotating_features | length > 0' "$CONFIG" >/dev/null 2>&1; then
    fail "$ASSERTION" \
      ".mutants_rotating_features missing or empty in $CONFIG (config drift must fail here)"
  fi
}

# b. matrix wiring: job-level outputs mapping, no cancellation, fromJSON of
#    the job output (never a dependency's step outputs).
check_matrix_wiring() {
  ASSERTION="baseline matrix wiring"
  extract_job "$WORKFLOW" mutants-baseline-matrix "$WORK/setup.job"
  extract_job "$WORKFLOW" mutants-baseline "$WORK/baseline.job"
  if [[ ! -s "$WORK/setup.job" ]]; then
    fail "$ASSERTION" "job mutants-baseline-matrix not found in $WORKFLOW"
  fi
  if [[ ! -s "$WORK/baseline.job" ]]; then
    fail "$ASSERTION" "job mutants-baseline not found in $WORKFLOW"
  fi

  require "$ASSERTION" \
    'setup job does not declare the job-level outputs mapping matrix: ${{ steps.emit.outputs.matrix }} (needs exposes job outputs only)' \
    'matrix: ${{ steps.emit.outputs.matrix }}' "$WORK/setup.job"
  require "$ASSERTION" \
    "mutants-baseline lacks fail-fast: false (one dead leg must not cancel the others)" \
    'fail-fast: false' "$WORK/baseline.job"
  if ! grep -qE '^[[:space:]]+matrix:$' "$WORK/baseline.job"; then
    fail "$ASSERTION" "mutants-baseline has no matrix: key"
  fi
  require "$ASSERTION" \
    "mutants-baseline matrix does not read the setup job output" \
    'file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}' \
    "$WORK/baseline.job"

  if grep -Fq '.outputs.emit.outputs' "$WORKFLOW"; then
    fail "$ASSERTION" \
      "found .outputs.emit.outputs — needs exposes job outputs, not a dependency's step outputs"
  fi
}

# c. setup job: key exists and its emit step parses the single source of truth.
check_setup_job() {
  ASSERTION="baseline matrix setup job"
  if ! grep -qE '^  mutants-baseline-matrix:$' "$WORKFLOW"; then
    fail "$ASSERTION" "no mutants-baseline-matrix job key in $WORKFLOW"
  fi
  extract_job "$WORKFLOW" mutants-baseline-matrix "$WORK/setup.job"
  require "$ASSERTION" \
    "setup job emit step does not read .cargo/mutants.toml (single source of truth)" \
    '.cargo/mutants.toml' "$WORK/setup.job"
  require "$ASSERTION" \
    "setup job emit step does not use tomllib" \
    'tomllib' "$WORK/setup.job"
}

# d. cache keys: every matrix leg shares one install cache, so no key (nor a
#    restore-keys block continuation line) may reference the matrix value.
check_cache_keys() {
  ASSERTION="cache keys"
  local offenders
  offenders="$(awk '
    function indent(s,   i) {
      i = 0
      while (i < length(s) && substr(s, i + 1, 1) == " ") i++
      return i
    }
    {
      if (in_block) {
        if ($0 ~ /^[[:space:]]*$/) next
        if (indent($0) > block_indent) {
          if ($0 ~ /matrix/) print FNR ": " $0
          next
        }
        in_block = 0
      }
      if ($0 ~ /^[[:space:]]*(key|restore-keys):[[:space:]]*\|[[:space:]]*$/) {
        in_block = 1
        block_indent = indent($0)
        next
      }
      if ($0 ~ /^[[:space:]]*(key|restore-keys):/ && $0 ~ /matrix/) print FNR ": " $0
    }
  ' "$WORKFLOW")"
  if [[ -n "$offenders" ]]; then
    fail "$ASSERTION" \
      "cache key references the matrix (${offenders//$'\n'/ | }) — legs must share the install cache"
  fi
}

# e. exit record on every path, captured from the pipeline, and no retry loop.
check_exit_record() {
  ASSERTION="exit record and no retry"
  extract_job "$WORKFLOW" mutants-baseline "$WORK/baseline.job"
  require "$ASSERTION" \
    "baseline run step does not write target-mutants/exit-code" \
    'echo "exit=$ec" > target-mutants/exit-code' "$WORK/baseline.job"
  require "$ASSERTION" \
    'baseline run step does not capture the pipeline exit (pipefail + || ec=$?)' \
    '| tee target-mutants/run.json || ec=$?' "$WORK/baseline.job"
  if grep -qE 'for[[:space:]]+attempt' "$WORK/baseline.job"; then
    fail "$ASSERTION" "baseline job has a retry loop (for attempt); the pinned shape never retries"
  fi
  if grep -qE '(^|[^[:alnum:]_])while[[:space:]]' "$WORK/baseline.job"; then
    fail "$ASSERTION" "baseline job has a while loop; the pinned shape never retries"
  fi
}

# f. summary + slug evidence survive a failed run step.
check_summary_and_slug() {
  ASSERTION="summary and slug evidence"
  local step found_summary=0 found_slug=0
  extract_job "$WORKFLOW" mutants-baseline "$WORK/baseline.job"
  split_steps "$WORK/baseline.job" "$WORK/steps"

  for step in "$WORK"/steps/step-*; do
    [[ -f "$step" ]] || continue
    if grep -Fq 'GITHUB_STEP_SUMMARY' "$step" && grep -Fq 'if: always()' "$step"; then
      found_summary=1
    fi
    if grep -Fq 'id: slug' "$step" && grep -Fq 'if: always()' "$step"; then
      found_slug=1
    fi
  done

  if [[ "$found_summary" -eq 0 ]]; then
    fail "$ASSERTION" \
      "no if: always() step writes GITHUB_STEP_SUMMARY in mutants-baseline"
  fi
  if [[ "$found_slug" -eq 0 ]]; then
    fail "$ASSERTION" \
      "the id: slug step does not carry if: always() (a failed leg would upload under an empty name)"
  fi
}

# g. job-level retry (design D5): a second matrix job over the SAME emitted
#    legs, gated on the base job's failure, marked RETRY, and still loop-free.
check_retry_job() {
  ASSERTION="baseline retry job (design D5)"
  extract_job "$WORKFLOW" mutants-baseline-retry "$WORK/retry.job"
  if [[ ! -s "$WORK/retry.job" ]]; then
    fail "$ASSERTION" "job mutants-baseline-retry not found in $WORKFLOW"
  fi

  local needs_line
  needs_line="$(grep -E '^    needs:' "$WORK/retry.job" || true)"
  if [[ -z "$needs_line" ]]; then
    fail "$ASSERTION" "retry job has no needs: line"
  fi
  if ! grep -Fq 'mutants-baseline-matrix' <<<"$needs_line"; then
    fail "$ASSERTION" \
      "retry job needs does not include mutants-baseline-matrix (matrix source)"
  fi
  if ! sed 's/mutants-baseline-matrix//g' <<<"$needs_line" | grep -Fq 'mutants-baseline'; then
    fail "$ASSERTION" \
      "retry job needs does not include mutants-baseline (the gated base job)"
  fi

  require "$ASSERTION" \
    "retry job gating must be the literal always() && failure expression" \
    "if: always() && needs.mutants-baseline.result == 'failure'" "$WORK/retry.job"
  require "$ASSERTION" \
    "retry job lacks fail-fast: false (one dead leg must not cancel the others)" \
    'fail-fast: false' "$WORK/retry.job"
  require "$ASSERTION" \
    "retry job matrix does not read the emitter job output (no hand copy of legs)" \
    'file: ${{ fromJSON(needs.mutants-baseline-matrix.outputs.matrix).file }}' \
    "$WORK/retry.job"
  require "$ASSERTION" \
    "retry summary heading lacks the (RETRY) leg marker" \
    'leg (RETRY)' "$WORK/retry.job"
  require "$ASSERTION" \
    "retry upload does not use the retry artifact prefix" \
    'art-mutants-baseline-retry-' "$WORK/retry.job"
  if grep -qE 'for[[:space:]]+attempt' "$WORK/retry.job"; then
    fail "$ASSERTION" "retry job has an in-step retry loop (for attempt); the retry is the job"
  fi
  if grep -qE '(^|[^[:alnum:]_])while[[:space:]]' "$WORK/retry.job"; then
    fail "$ASSERTION" "retry job has a while loop; the retry is the job"
  fi
}

# h. rotating evidence parity (design D7): the baseline run-step record minus
#    the retry, plus an always-on summary and the two new upload paths.
check_rotating_evidence() {
  ASSERTION="rotating evidence parity (design D7)"
  extract_job "$WORKFLOW" mutants-rotating "$WORK/rotating.job"
  if [[ ! -s "$WORK/rotating.job" ]]; then
    fail "$ASSERTION" "job mutants-rotating not found in $WORKFLOW"
  fi

  require "$ASSERTION" \
    "rotating run step does not write target-mutants/exit-code" \
    'echo "exit=$ec" > target-mutants/exit-code' "$WORK/rotating.job"
  require "$ASSERTION" \
    'rotating run step does not capture the pipeline exit (|| ec=$?)' \
    '|| ec=$?' "$WORK/rotating.job"
  require "$ASSERTION" \
    "rotating run step does not capture stderr to target-mutants/stderr.log" \
    '2> >(tee target-mutants/stderr.log' "$WORK/rotating.job"

  split_steps "$WORK/rotating.job" "$WORK/rotating-steps"
  local step found_summary=0 found_upload=0
  for step in "$WORK"/rotating-steps/step-*; do
    [[ -f "$step" ]] || continue
    if grep -Fq 'GITHUB_STEP_SUMMARY' "$step" && grep -Fq 'if: always()' "$step"; then
      found_summary=1
    fi
    if grep -Fq 'actions/upload-artifact' "$step" &&
      grep -Fq 'target-mutants/exit-code' "$step" &&
      grep -Fq 'target-mutants/stderr.log' "$step"; then
      found_upload=1
    fi
  done
  if [[ "$found_summary" -eq 0 ]]; then
    fail "$ASSERTION" \
      "no if: always() step writes GITHUB_STEP_SUMMARY in mutants-rotating"
  fi
  if [[ "$found_upload" -eq 0 ]]; then
    fail "$ASSERTION" \
      "rotating upload list lacks target-mutants/exit-code or target-mutants/stderr.log"
  fi
}


# i. mutants run-step timeout cap: each mutants job's xtask mutants run step
#    carries timeout-minutes: 300 (smaller than the job's timeout-minutes),
#    so summary and evidence upload still run after an overrun (ruling
#    e_opus 2026-12-31, run 52605125810).
check_mutants_step_timeout() {
  ASSERTION="mutants run-step timeout cap"
  local job job_timeout step found
  for job in mutants-baseline mutants-baseline-retry mutants-rotating; do
    extract_job "$WORKFLOW" "$job" "$WORK/${job}.timeout.job"
    if [[ ! -s "$WORK/${job}.timeout.job" ]]; then
      fail "$ASSERTION" "job $job not found in $WORKFLOW"
    fi
    job_timeout=$(grep -E '^    timeout-minutes: [0-9]+$' "$WORK/${job}.timeout.job" | head -1 | awk '{print $2}' || true)
    if [[ -z "$job_timeout" ]]; then
      fail "$ASSERTION" "job $job lacks job-level timeout-minutes"
    fi
    rm -rf "$WORK/${job}-timeout-steps"
    split_steps "$WORK/${job}.timeout.job" "$WORK/${job}-timeout-steps"
    found=0
    for step in "$WORK/${job}-timeout-steps"/step-*; do
      [[ -f "$step" ]] || continue
      if grep -Fq 'xtask" mutants' "$step"; then
        if ! grep -Eq '^        timeout-minutes: 300$' "$step"; then
          fail "$ASSERTION" "run step in $job lacks timeout-minutes: 300"
        fi
        found=1
      fi
    done
    if [[ "$found" -eq 0 ]]; then
      fail "$ASSERTION" "no xtask mutants run step with timeout-minutes: 300 found in $job"
    fi
    if [[ "$job_timeout" -le 300 ]]; then
      fail "$ASSERTION" "$job timeout-minutes ($job_timeout) must exceed the 300min step cap"
    fi
  done
}

# j. report wiring: the retry job is a report dependency and its raw result is
#    passed to the body script (design D5/D6).
check_report_needs_retry() {
  ASSERTION="report needs retry"
  extract_job "$WORKFLOW" report "$WORK/report.job"
  if [[ ! -s "$WORK/report.job" ]]; then
    fail "$ASSERTION" "job report not found in $WORKFLOW"
  fi

  local needs_line
  needs_line="$(grep -E '^    needs:' "$WORK/report.job" || true)"
  if ! grep -Fq 'mutants-baseline-retry' <<<"$needs_line"; then
    fail "$ASSERTION" "report job needs does not list mutants-baseline-retry"
  fi
  require "$ASSERTION" \
    "report job does not pass RETRY_RESULT to the body script" \
    'RETRY_RESULT: ${{ needs.mutants-baseline-retry.result }}' "$WORK/report.job"
}

# j. verus-proof job (ADR-0107 Pilot 1): 5 workflow pins, pinned toolchain
#    components, lockfile drift check, SHA-256 verification, version.json check,
#    cold-checkout assertion, and fail-closed evidence upload.
check_verus_proof_job() {
  ASSERTION="verus-proof job"
  require "$ASSERTION" \
    "workflow env does not define VERUS_VERSION" \
    '  VERUS_VERSION:' "$WORKFLOW"
  require "$ASSERTION" \
    "workflow env does not define VERUS_RUST_VERSION" \
    '  VERUS_RUST_VERSION:' "$WORKFLOW"
  require "$ASSERTION" \
    "workflow env does not define VERUS_Z3_VERSION" \
    '  VERUS_Z3_VERSION:' "$WORKFLOW"
  require "$ASSERTION" \
    "workflow env does not define VERUS_VSTD_VERSION" \
    '  VERUS_VSTD_VERSION:' "$WORKFLOW"
  require "$ASSERTION" \
    "workflow env does not define VERUS_X86_LINUX_SHA256" \
    '  VERUS_X86_LINUX_SHA256:' "$WORKFLOW"

  extract_job "$WORKFLOW" verus-proof "$WORK/verus.job"
  if [[ ! -s "$WORK/verus.job" ]]; then
    fail "$ASSERTION" "job verus-proof not found in $WORKFLOW"
  fi

  require "$ASSERTION" \
    "verus-proof toolchain lacks components: rustc-dev, llvm-tools" \
    'components: rustc-dev, llvm-tools' "$WORK/verus.job"
  require "$ASSERTION" \
    "verus-proof lacks verification lockfile drift check" \
    'cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml' \
    "$WORK/verus.job"
  require "$ASSERTION" \
    "verus-proof lacks SHA-256 archive verification (sha256sum -c)" \
    'sha256sum -c' "$WORK/verus.job"
  require "$ASSERTION" \
    "verus-proof lacks unpacked version.json check" \
    'version.json' "$WORK/verus.job"
  require "$ASSERTION" \
    "verus-proof lacks Cold-checkout assertion" \
    'Cold-checkout assertion' "$WORK/verus.job"
  require "$ASSERTION" \
    "verus-proof lacks art-verus-proof artifact upload" \
    'art-verus-proof' "$WORK/verus.job"
  require "$ASSERTION" \
    "verus-proof artifact upload lacks if-no-files-found: error" \
    'if-no-files-found: error' "$WORK/verus.job"
}

# k. report wiring: verus-proof is a report dependency and its raw result is
#    passed to the body script.
check_report_needs_verus() {
  ASSERTION="report needs verus"
  extract_job "$WORKFLOW" report "$WORK/report.job"
  if [[ ! -s "$WORK/report.job" ]]; then
    fail "$ASSERTION" "job report not found in $WORKFLOW"
  fi

  local needs_line
  needs_line="$(grep -E '^    needs:' "$WORK/report.job" || true)"
  if ! grep -Fq 'verus-proof' <<<"$needs_line"; then
    fail "$ASSERTION" "report job needs does not list verus-proof"
  fi
  require "$ASSERTION" \
    "report job does not pass VERUS_RESULT to the body script" \
    'VERUS_RESULT: ${{ needs.verus-proof.result }}' "$WORK/report.job"
}

# l. kani-proof job (ADR-0107 Stage 0b-b): 3 workflow pins, pinned toolchain
#    components, SHA-256 verification, archive toolchain/rustc version checks,
#    cache-targets: false, cold-checkout assertion, and fail-closed upload.
check_kani_proof_job() {
  ASSERTION="kani-proof job"
  require "$ASSERTION" \
    "workflow env does not define KANI_VERSION" \
    '  KANI_VERSION:' "$WORKFLOW"
  require "$ASSERTION" \
    "workflow env does not define KANI_RUST_TOOLCHAIN" \
    '  KANI_RUST_TOOLCHAIN:' "$WORKFLOW"
  require "$ASSERTION" \
    "workflow env does not define KANI_X86_LINUX_SHA256" \
    '  KANI_X86_LINUX_SHA256:' "$WORKFLOW"

  extract_job "$WORKFLOW" kani-proof "$WORK/kani.job"
  if [[ ! -s "$WORK/kani.job" ]]; then
    fail "$ASSERTION" "job kani-proof not found in $WORKFLOW"
  fi

  require "$ASSERTION" \
    "kani-proof toolchain lacks components: llvm-tools, rustc-dev, rust-src, rustfmt" \
    'components: llvm-tools, rustc-dev, rust-src, rustfmt' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof lacks RUSTUP_TOOLCHAIN override (root rust-toolchain.toml pins stable)" \
    'RUSTUP_TOOLCHAIN: nightly-2026-08-21' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof lacks SHA-256 archive verification (sha256sum -c)" \
    'sha256sum -c' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof lacks unpacked rust-toolchain-version check" \
    'rust-toolchain-version' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof lacks unpacked rustc-version check" \
    'rustc-version' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof rust-cache lacks cache-targets: false" \
    'cache-targets: false' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof lacks Cold-checkout assertion" \
    'Cold-checkout assertion' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof lacks art-kani-proof artifact upload" \
    'art-kani-proof' "$WORK/kani.job"
  require "$ASSERTION" \
    "kani-proof artifact upload lacks if-no-files-found: error" \
    'if-no-files-found: error' "$WORK/kani.job"
}

# m. report wiring: kani-proof is a report dependency and its raw result is
#    passed to the body script.
check_report_needs_kani() {
  ASSERTION="report needs kani"
  extract_job "$WORKFLOW" report "$WORK/report.job"
  if [[ ! -s "$WORK/report.job" ]]; then
    fail "$ASSERTION" "job report not found in $WORKFLOW"
  fi

  local needs_line
  needs_line="$(grep -E '^    needs:' "$WORK/report.job" || true)"
  if ! grep -Fq 'kani-proof' <<<"$needs_line"; then
    fail "$ASSERTION" "report job needs does not list kani-proof"
  fi
  require "$ASSERTION" \
    "report job does not pass KANI_RESULT to the body script" \
    'KANI_RESULT: ${{ needs.kani-proof.result }}' "$WORK/report.job"
}

# ---------------------------------------------------------------------------
# Runner
# ---------------------------------------------------------------------------

main() {
  local f
  for f in "$WORKFLOW" "$CI_WORKFLOW" "$CONFIG"; do
    if [[ ! -f "$f" ]]; then
      printf 'FATAL: required file not found: %s (run from the repo root)\n' "$f" >&2
      exit 2
    fi
  done

  local checks=(
    check_rotating_features_guard
    check_rotating_features_no_literal
    check_config_field
    check_matrix_wiring
    check_setup_job
    check_cache_keys
    check_exit_record
    check_summary_and_slug
    check_retry_job
    check_rotating_evidence
    check_mutants_step_timeout
    check_report_needs_retry
    check_verus_proof_job
    check_report_needs_verus
    check_kani_proof_job
    check_report_needs_kani
  )

  local name
  for name in "${checks[@]}"; do
    ASSERTION="$name"
    "$name"
    printf 'PASS: %s\n' "$ASSERTION"
    PASSED=$((PASSED + 1))
  done

  printf '%d passed, %d failed\n' "$PASSED" "$FAILED"
}

main "$@"
