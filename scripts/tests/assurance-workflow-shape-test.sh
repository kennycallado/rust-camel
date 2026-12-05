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
# no assertion beyond the ones below covers its contents.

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
