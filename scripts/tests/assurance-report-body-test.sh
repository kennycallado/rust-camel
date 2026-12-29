#!/usr/bin/env bash
# shellcheck shell=bash
#
# assurance-report-body-test.sh — offline scenario battery for
# scripts/assurance-report-body.sh and the "Publish issue" step of
# .github/workflows/assurance-monthly.yml (bd rc-g3nls).
#
# No network access is performed. A stub `gh` on PATH serves
# `gh issue list`, `gh issue view` and `gh issue create` and records every
# call. Any invocation the stub does not implement exits 64 and is appended to
# $STUB_UNEXPECTED_LOG, which is asserted empty after every publish scenario.
#
# Usage: bash scripts/tests/assurance-report-body-test.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
BODY_SCRIPT="$REPO_ROOT/scripts/assurance-report-body.sh"
WORKFLOW="$REPO_ROOT/.github/workflows/assurance-monthly.yml"

# Survivor .name values baked into the shared outcomes fixture. Sorted order is
# SURVIVOR_A then SURVIVOR_B.
SURVIVOR_A="crates/camel-core/src/a.rs:10: replace + with -"
SURVIVOR_B="crates/camel-core/src/b.rs:20: replace true with false"

# Per-file baseline legs (rc-adxy9): the workflow fans examine_globs out as a
# matrix and uploads art-mutants-baseline-<slug>, slug = file with '/'.
LEG_SSRF="crates/camel-api/src/ssrf.rs"
LEG_MQTT="crates/components/camel-mqtt/src/config.rs"
LEG_JMS="crates/components/camel-jms/src/config.rs"
LEG_SURV_SSRF="crates/camel-api/src/ssrf.rs:10: replace a with b"
LEG_SURV_MQTT="crates/components/camel-mqtt/src/config.rs:20: replace x with y"
LEG_SURV_JMS="crates/components/camel-jms/src/config.rs:30: replace p with q"

# Retry fixtures (design D5/D6): each leg/variant carries a DISTINCT survivor
# name so the merged marker block proves which candidate dir was resolved —
# rank decides, not upload recency.
RETRY_A_BASE="crates/camel-api/src/ssrf.rs:11: replace base a with retry b"
RETRY_A_RETRY="crates/camel-api/src/ssrf.rs:12: replace base c with retry d"
RETRY_B_BASE="crates/components/camel-mqtt/src/config.rs:21: replace base x with retry y"
RETRY_B_RETRY="crates/components/camel-mqtt/src/config.rs:22: replace base z with retry w"
RETRY_TIE_BASE="crates/camel-api/src/ssrf.rs:13: replace tie base with tie retry"
RETRY_TIE_RETRY="crates/camel-api/src/ssrf.rs:14: replace tie retry with tie base"

ROOT="$(mktemp -d)"
trap 'rm -rf "$ROOT"' EXIT

# Per-test working directory, set by the runner before each test function.
WORK=""

# ---------------------------------------------------------------------------
# Fixtures
# ---------------------------------------------------------------------------

# Valid cargo-mutants outcomes: 2 missed, 1 caught, 1 unviable.
make_outcomes() {
  local dir="$1"
  mkdir -p "$dir"
  cat >"$dir/outcomes.json" <<JSON
{"outcomes":[
  {"summary":"MissedMutant","scenario":{"Mutant":{"name":"$SURVIVOR_A"}}},
  {"summary":"MissedMutant","scenario":{"Mutant":{"name":"$SURVIVOR_B"}}},
  {"summary":"CaughtMutant","scenario":{"Mutant":{"name":"crates/camel-core/src/c.rs:30: replace 1 with 0"}}},
  {"summary":"UnviableMutant","scenario":{"Mutant":{"name":"crates/camel-core/src/d.rs:40: replace 2 with 3"}}}
]}
JSON
}

# Valid outcomes with ZERO MissedMutant entries (empty survivor marker set).
make_outcomes_zero_missed() {
  local dir="$1"
  mkdir -p "$dir"
  cat >"$dir/outcomes.json" <<'JSON'
{"outcomes":[
  {"summary":"CaughtMutant","scenario":{"Mutant":{"name":"crates/camel-core/src/c.rs:30: replace 1 with 0"}}},
  {"summary":"UnviableMutant","scenario":{"Mutant":{"name":"crates/camel-core/src/d.rs:40: replace 2 with 3"}}}
]}
JSON
}

# One baseline matrix leg as the upload-artifact tree materialises it
# (rc-adxy9): artifact root art-mutants-baseline-<slug> (slug = file with
# '/' -> '-') holding mutants.out/outcomes.json and exit-code. The
# unmutated-baseline entry has a STRING scenario ("Baseline"); mutant entries
# carry an OBJECT scenario — the merge filter must compare the string form.
make_baseline_leg() {
  local root="$1" file="$2" survivor="$3" code="$4"
  local dir="$root/art-mutants-baseline-${file//\//-}"
  mkdir -p "$dir/mutants.out"
  cat >"$dir/mutants.out/outcomes.json" <<JSON
{"outcomes":[
  {"scenario":"Baseline","summary":"Success"},
  {"summary":"MissedMutant","scenario":{"Mutant":{"name":"$survivor"}}},
  {"summary":"CaughtMutant","scenario":{"Mutant":{"name":"$file:30: replace 1 with 0"}}},
  {"summary":"UnviableMutant","scenario":{"Mutant":{"name":"$file:40: replace 2 with 3"}}}
]}
JSON
  printf 'exit=%s\n' "$code" >"$dir/exit-code"
}

# One baseline RETRY leg as the retry job uploads it (design D5/D6): artifact
# root art-mutants-baseline-retry-<slug> (slug = file with '/' -> '-').
#   with_outcomes 0  -> no outcomes.json (a retry that died before flushing
#                       uploads only stderr.log)
#   exit_record none -> no exit-code file (died before the record was written)
# Both are the cases the ranked resolver must not turn into MISSING.
make_retry_leg() {
  local root="$1" file="$2" survivor="$3" with_outcomes="$4" exit_record="$5"
  local dir="$root/art-mutants-baseline-retry-${file//\//-}"
  mkdir -p "$dir/mutants.out"
  printf 'runner lost; retrying leg %s\n' "$file" >"$dir/stderr.log"
  if [[ "$with_outcomes" == 1 ]]; then
    cat >"$dir/mutants.out/outcomes.json" <<JSON
{"outcomes":[
  {"scenario":"Baseline","summary":"Success"},
  {"summary":"MissedMutant","scenario":{"Mutant":{"name":"$survivor"}}},
  {"summary":"CaughtMutant","scenario":{"Mutant":{"name":"$file:30: replace 1 with 0"}}},
  {"summary":"UnviableMutant","scenario":{"Mutant":{"name":"$file:40: replace 2 with 3"}}}
]}
JSON
  fi
  case "$exit_record" in
    0) printf 'exit=0\n' >"$dir/exit-code" ;;
    1) printf 'exit=1\n' >"$dir/exit-code" ;;
    none) ;;
    *)
      printf 'make_retry_leg: bad exit_record %s\n' "$exit_record" >&2
      return 1
      ;;
  esac
}

# .cargo/mutants.toml at the artifacts root: the report script reads
# examine_globs to know which baseline legs it must see.
make_mutants_toml() {
  local root="$1" first=1 g
  shift
  mkdir -p "$root/.cargo"
  {
    printf 'examine_globs = ['
    for g in "$@"; do
      if [[ $first -eq 1 ]]; then first=0; else printf ', '; fi
      printf '"%s"' "$g"
    done
    printf ']\n'
  } >"$root/.cargo/mutants.toml"
}

make_fuzz() {
  local dir="$1"
  mkdir -p "$dir"
  cat >"$dir/fuzz-findings.txt" <<'TXT'
CLEAN camel-core-parse
CRASH-OR-ERROR camel-core-route exit=134 (see deep-camel-core-route.log excerpt below)
TXT
}

make_rationale() {
  local dir="$1"
  mkdir -p "$dir"
  printf 'Rotated camel-core/src/a.rs: this window targets parser boundaries.\n' \
    >"$dir/rotation-rationale.txt"
}

# next_candidates lives at $dir/.github/assurance-monthly.json, matching the
# path the report script reads under ARTIFACTS_ROOT.
make_config() {
  local dir="$1"
  mkdir -p "$dir/.github"
  cat >"$dir/.github/assurance-monthly.json" <<'JSON'
{"next_candidates":["a","b"]}
JSON
}

# LCA-shaped artifact tree as download-artifact materialises it:
#   art-mutants-baseline-<slug>/mutants.out/<run>/outcomes.json
#   art-mutants-baseline-<slug>/exit-code
#   art-mutants-rotating/mut-wt/target-mutants/<run>/{outcomes,rotation-rationale}
#   art-fuzz-deep/<state>/fuzz-findings.txt
make_baseline_artifact() {
  local root="$1"
  local leg="$root/art-mutants-baseline-crates-camel-api-src-ssrf.rs"
  make_outcomes "$leg/mutants.out/run-2026-11"
  printf 'exit=0\n' >"$leg/exit-code"
}

make_rotating_artifact() {
  local root="$1"
  local dir="$root/art-mutants-rotating/mut-wt/target-mutants/run-2026-11"
  make_outcomes "$dir"
  make_rationale "$dir"
}

make_fuzz_artifact() {
  local root="$1"
  make_fuzz "$root/art-fuzz-deep/deep-state"
}

make_config_artifact() {
  local root="$1"
  make_config "$root"
}

make_verus_artifact() {
  local root="$1"
  local dir="$root/art-verus-proof"
  mkdir -p "$dir"
  cat >"$dir/verus-summary.txt" <<'TXT'
status=PASS
verify_exit=0
oracle_exit=0
verify_results=verification results:: 12 verified, 0 errors
TXT
}

make_verus_failed_proof_artifact() {
  local root="$1"
  local dir="$root/art-verus-proof"
  mkdir -p "$dir"
  cat >"$dir/verus-summary.txt" <<'TXT'
status=FAIL
verify_exit=1
oracle_exit=0
verify_results=verification results:: 11 verified, 1 errors
error: assertion failed in lemma_compaction_replay_equivalence
TXT
}

make_kani_artifact() {
  local root="$1"
  local dir="$root/art-kani-proof"
  mkdir -p "$dir"
  cat >"$dir/kani-summary.txt" <<'TXT'
status=PASS
kani_exit=0
kani_results=Complete - 4 successfully verified harnesses, 0 failures, 4 total
TXT
}

make_kani_failed_proof_artifact() {
  local root="$1"
  local dir="$root/art-kani-proof"
  mkdir -p "$dir"
  cat >"$dir/kani-summary.txt" <<'TXT'
status=FAIL
kani_exit=1
kani_results=Complete - 3 successfully verified harnesses, 1 failures, 4 total
FAILED: assertion failed in kani_ipv4_mapped_parity
TXT
}

# Complete evidence tree: baseline outcomes + rotating outcomes/rationale +
# fuzz findings + rotation config + verus summary + kani summary.
make_all_present() {
  local root="$1"
  make_baseline_artifact "$root"
  make_rotating_artifact "$root"
  make_fuzz_artifact "$root"
  make_config_artifact "$root"
  make_verus_artifact "$root"
  make_kani_artifact "$root"
}

# ---------------------------------------------------------------------------
# Stub gh
# ---------------------------------------------------------------------------

write_gh_stub() {
  local stub="$1"
  mkdir -p "$(dirname "$stub")"
  cat >"$stub" <<'STUB'
#!/usr/bin/env bash
# Stub `gh` for scripts/tests/assurance-report-body-test.sh. Never touches the
# network. Behaviour is driven by $STUB_PREV_EXISTS / $STUB_PREV_NUMBER.
set -euo pipefail

unexpected() {
  printf '%s\n' "$*" >>"$STUB_UNEXPECTED_LOG"
  printf 'stub gh: %s\n' "$*" >&2
  exit 64
}

has_arg() {
  local needle="$1" arg
  shift
  for arg in "$@"; do
    [[ "$arg" == "$needle" ]] && return 0
  done
  return 1
}

if [[ "${1:-}" == "issue" && "${2:-}" == "list" ]]; then
  has_arg --state "$@" || unexpected "issue list without --state: $*"
  has_arg --search "$@" || unexpected "issue list without --search: $*"
  has_arg --json "$@" || unexpected "issue list without --json: $*"
  if [[ "${STUB_PREV_EXISTS:-0}" == "1" ]]; then
    printf '%s\n' "${STUB_PREV_NUMBER:-123}"
  else
    printf '\n'
  fi
  exit 0
fi

if [[ "${1:-}" == "issue" && "${2:-}" == "view" ]]; then
  [[ "${STUB_PREV_EXISTS:-0}" == "1" ]] || unexpected "issue view with no previous issue"
  [[ "${3:-}" == "${STUB_PREV_NUMBER:-123}" ]] || unexpected "unexpected view number ${3:-<none>}"
  has_arg --json "$@" || unexpected "issue view without --json: $*"
  has_arg body "$@" || unexpected "issue view without body field: $*"
  cat <<'BODY'
# assurance-monthly: 2026-10

<!--baseline-data-start-->
old/crate/src/old.rs:1: replace old with new
<!--baseline-data-end-->
BODY
  exit 0
fi

if [[ "${1:-}" == "issue" && "${2:-}" == "create" ]]; then
  title=""
  body_file=""
  args=("${@:3}")
  i=0
  while (( i < ${#args[@]} )); do
    case "${args[$i]}" in
      --title)
        title="${args[$((i + 1))]:-}"
        i=$((i + 2))
        ;;
      --body-file)
        body_file="${args[$((i + 1))]:-}"
        i=$((i + 2))
        ;;
      *)
        unexpected "unexpected create argument ${args[$i]}"
        ;;
    esac
  done
  [[ -n "$title" ]] || unexpected "issue create without --title"
  [[ -n "$body_file" ]] || unexpected "issue create without --body-file"
  printf 'title %s\n' "$title" >>"$STUB_CREATE_LOG"
  printf 'body-file %s\n' "$body_file" >>"$STUB_CREATE_LOG"
  cp "$body_file" "$STUB_CREATED_BODY"
  exit 0
fi

unexpected "unhandled invocation: $*"
STUB
  chmod +x "$stub"
}

# ---------------------------------------------------------------------------
# Publish-step extraction
# ---------------------------------------------------------------------------

# Extract the shell of the "Publish issue" step from the workflow.
# usage: extract_publish_step <workflow> <out.sh>
extract_publish_step() {
  local workflow="$1" out="$2"
  local raw="$WORK/publish-step.raw"
  local start base

  awk '
    seen && /^[[:space:]]*- name:/ { exit }
    /name: Publish issue/ { seen = 1 }
    seen { print }
  ' "$workflow" >"$raw"

  if ! grep -q 'name: Publish issue' "$raw"; then
    FAIL_DETAIL="workflow has no 'name: Publish issue' step"
    return 1
  fi

  start="$(awk '/^[[:space:]]*run: [|]$/ { print NR; exit }' "$raw")"
  if [[ -z "$start" ]]; then
    FAIL_DETAIL="publish step has no 'run: |' block"
    return 1
  fi

  base="$(awk -v s="$start" 'NR > s && NF > 0 { match($0, /^ */); print RLENGTH; exit }' "$raw")"
  if [[ -z "$base" ]]; then
    FAIL_DETAIL="could not detect publish run-block indentation"
    return 1
  fi

  awk -v s="$start" -v b="$base" 'NR > s { print substr($0, b + 1) }' "$raw" >"$out"
}

# ---------------------------------------------------------------------------
# Harness
# ---------------------------------------------------------------------------

STATUS=0
PUBLISH_STATUS=0
FAIL_DETAIL=""
SKIP_DETAIL=""
# Body file the marker assertions read. Defaults to the plain run_body output;
# publish scenarios point it at their RUNNER_TEMP/issue-body.md.
BODY_SOURCE=""

# Run the body script for the current test directory.
# usage: run_body_to <artifacts-root> <body-out>
run_body_to() {
  local artifacts="$1" body="$2"
  : >"$WORK/env.out"

  set +e
  ARTIFACTS_ROOT="$artifacts" \
    OUT_BODY="$body" \
    OUT_ENV="$WORK/env.out" \
    FUZZ_RESULT="${SCEN_FUZZ_RESULT:-unknown}" \
    BASE_RESULT="${SCEN_BASE_RESULT:-unknown}" \
    RETRY_RESULT="${SCEN_RETRY_RESULT:-unknown}" \
    ROT_RESULT="${SCEN_ROT_RESULT:-unknown}" \
    VERUS_RESULT="${SCEN_VERUS_RESULT:-unknown}" \
    KANI_RESULT="${SCEN_KANI_RESULT:-unknown}" \
    bash "$BODY_SCRIPT" >"$WORK/stdout.log" 2>"$WORK/stderr.log"
  STATUS=$?
  set -e
}

run_body() {
  BODY_SOURCE="$WORK/body.md"
  run_body_to "$1" "$BODY_SOURCE"
}

# Run the extracted publish shell with a scenario-driven stub on PATH.
# usage: run_publish <runner-temp> <prev-exists 0|1> [prev-number]
run_publish() {
  local runner_temp="$1" prev_exists="$2" prev_number="${3:-123}"

  # Never let PATH fall through to a real, authenticated gh.
  if [[ ! -x "$WORK/bin/gh" ]]; then
    FAIL_DETAIL="gh stub missing: $WORK/bin/gh"
    return 1
  fi

  : >"$WORK/gh-create.log"
  : >"$WORK/gh-unexpected.log"
  rm -f "$WORK/created-body.md"

  set +e
  PATH="$WORK/bin:$PATH" \
    STAMP="$STAMP" \
    OUT_BASE="$OUT_BASE" \
    OUT_ROT="$OUT_ROT" \
    FUZZF="$FUZZF" \
    VERUSF="$VERUSF" \
    KANIF="$KANIF" \
    INFRA_MISSING="$INFRA_MISSING" \
    RUNNER_TEMP="$runner_temp" \
    STUB_PREV_EXISTS="$prev_exists" \
    STUB_PREV_NUMBER="$prev_number" \
    STUB_CREATE_LOG="$WORK/gh-create.log" \
    STUB_CREATED_BODY="$WORK/created-body.md" \
    STUB_UNEXPECTED_LOG="$WORK/gh-unexpected.log" \
    bash "$WORK/publish-step.sh" >"$WORK/publish.stdout" 2>"$WORK/publish.stderr"
  PUBLISH_STATUS=$?
  set -e
}

assert_status() {
  local want="$1"
  if [[ "$STATUS" -ne "$want" ]]; then
    FAIL_DETAIL="expected exit $want, got $STATUS; stdout=[$(tr '\n' '|' <"$WORK/stdout.log")] stderr=[$(tr '\n' '|' <"$WORK/stderr.log")]"
    return 1
  fi
}

assert_publish_status() {
  local want="$1"
  if [[ "$PUBLISH_STATUS" -ne "$want" ]]; then
    FAIL_DETAIL="publish expected exit $want, got $PUBLISH_STATUS; stdout=[$(tr '\n' '|' <"$WORK/publish.stdout")] stderr=[$(tr '\n' '|' <"$WORK/publish.stderr")]"
    return 1
  fi
}

assert_body_line() {
  local want="$1"
  if ! grep -Fxq -- "$want" "$WORK/body.md"; then
    FAIL_DETAIL="body missing exact line '$want'; body=[$(tr '\n' '|' <"$WORK/body.md")]"
    return 1
  fi
}

assert_body_contains() {
  local want="$1"
  if ! grep -Fq -- "$want" "$WORK/body.md"; then
    FAIL_DETAIL="body missing '$want'; body=[$(tr '\n' '|' <"$WORK/body.md")]"
    return 1
  fi
}

assert_body_not_contains() {
  local want="$1"
  if grep -Fq -- "$want" "$WORK/body.md"; then
    FAIL_DETAIL="body must not contain '$want'"
    return 1
  fi
}

assert_stderr_contains() {
  local want="$1"
  if ! grep -Fq -- "$want" "$WORK/stderr.log"; then
    FAIL_DETAIL="stderr missing '$want'; stderr=[$(tr '\n' '|' <"$WORK/stderr.log")]"
    return 1
  fi
}

# Assert zero lines containing MISSING (all evidence present).
assert_no_missing_lines() {
  if grep -Fq 'MISSING' "$WORK/body.md"; then
    FAIL_DETAIL="body must not contain MISSING lines; body=[$(tr '\n' '|' <"$WORK/body.md")]"
    return 1
  fi
}

# Read a value from the script's env file (GITHUB_ENV semantics).
env_value() {
  local key="$1"
  sed -n "s/^${key}=//p" "$WORK/env.out" | tail -n 1
}

assert_env_value() {
  local key="$1" want="$2" actual
  actual="$(env_value "$key")"
  if [[ "$actual" != "$want" ]]; then
    FAIL_DETAIL="env $key expected '$want', got '$actual'; env=[$(tr '\n' '|' <"$WORK/env.out")]"
    return 1
  fi
}

# Assert a space-separated env list (INFRA_MISSING) names the given token.
assert_env_token() {
  local key="$1" want="$2" actual tok
  actual="$(env_value "$key")"
  local -a tokens=()
  read -ra tokens <<<"$actual"
  for tok in "${tokens[@]}"; do
    if [[ "$tok" == "$want" ]]; then
      return 0
    fi
  done
  FAIL_DETAIL="env $key expected token '$want', got '$actual'"
  return 1
}

# Assert a space-separated env list (INFRA_MISSING) does NOT name the token.
assert_env_no_token() {
  local key="$1" unwanted="$2" actual tok
  actual="$(env_value "$key")"
  local -a tokens=()
  read -ra tokens <<<"$actual"
  for tok in "${tokens[@]}"; do
    if [[ "$tok" == "$unwanted" ]]; then
      FAIL_DETAIL="env $key must not name '$unwanted'; got '$actual'"
      return 1
    fi
  done
  return 0
}

assert_body_starts_with_stamp_heading() {
  local first
  first="$(head -n 1 "$WORK/body.md")"
  if [[ "$first" != "# assurance-monthly: "* ]]; then
    FAIL_DETAIL="body must start with '# assurance-monthly: <stamp>', got '$first'"
    return 1
  fi
}

assert_markers_present() {
  if [[ ! -f "${BODY_SOURCE:-}" ]]; then
    FAIL_DETAIL="marker source body not found: ${BODY_SOURCE:-<unset>}"
    return 1
  fi
  if ! grep -Fxq -- '<!--baseline-data-start-->' "$BODY_SOURCE" ||
    ! grep -Fxq -- '<!--baseline-data-end-->' "$BODY_SOURCE"; then
    FAIL_DETAIL="body missing baseline-data markers"
    return 1
  fi
}

# Assert the lines between the baseline-data markers equal the given list
# (already in sorted .name order).
assert_markers_exactly() {
  local actual="$WORK/markers.actual"
  local expected="$WORK/markers.expected"
  if [[ ! -f "${BODY_SOURCE:-}" ]]; then
    FAIL_DETAIL="marker source body not found: ${BODY_SOURCE:-<unset>}"
    return 1
  fi
  awk '/<!--baseline-data-start-->/{inside=1; next} /<!--baseline-data-end-->/{inside=0} inside' \
    "$BODY_SOURCE" >"$actual"
  if [[ $# -gt 0 ]]; then
    printf '%s\n' "$@" >"$expected"
  else
    : >"$expected"
  fi
  if ! diff -u "$expected" "$actual" >"$WORK/markers.diff" 2>&1; then
    FAIL_DETAIL="baseline marker content mismatch: $(tr '\n' '|' <"$WORK/markers.diff")"
    return 1
  fi
}

assert_create_title() {
  local want="title $1"
  if ! grep -Fxq -- "$want" "$WORK/gh-create.log"; then
    FAIL_DETAIL="gh issue create title mismatch; expected '$want'; log=[$(tr '\n' '|' <"$WORK/gh-create.log")]"
    return 1
  fi
}

assert_create_reached() {
  if ! grep -q '^title ' "$WORK/gh-create.log"; then
    FAIL_DETAIL="gh issue create was never reached; publish stderr=[$(tr '\n' '|' <"$WORK/publish.stderr")]"
    return 1
  fi
}

assert_unexpected_empty() {
  if [[ -s "$WORK/gh-unexpected.log" ]]; then
    FAIL_DETAIL="unexpected gh invocation recorded: $(tr '\n' '|' <"$WORK/gh-unexpected.log")"
    return 1
  fi
}

assert_created_body_contains() {
  local want="$1"
  if ! grep -Fq -- "$want" "$WORK/created-body.md"; then
    FAIL_DETAIL="created body missing '$want'; body=[$(tr '\n' '|' <"$WORK/created-body.md")]"
    return 1
  fi
}

assert_created_body_not_contains() {
  local want="$1"
  if grep -Fq -- "$want" "$WORK/created-body.md"; then
    FAIL_DETAIL="created body must not contain '$want'"
    return 1
  fi
}

# Created body must begin with the pre-publish script body (the publish step
# may append the survivor diff to the same file).
assert_created_body_prefix() {
  local expected="$1"
  local bytes
  bytes="$(wc -c <"$expected")"
  if ! head -c "$bytes" "$WORK/created-body.md" | cmp -s - "$expected"; then
    FAIL_DETAIL="created body does not start with the script body"
    return 1
  fi
}

assert_created_body_equals() {
  local expected="$1"
  if ! cmp -s "$expected" "$WORK/created-body.md"; then
    FAIL_DETAIL="created body differs from the script body"
    return 1
  fi
}

# ---------------------------------------------------------------------------
# Scenarios: body construction
# ---------------------------------------------------------------------------

t_all_present() {
  make_all_present "$WORK/artifacts"
  SCEN_FUZZ_RESULT=failure
  SCEN_BASE_RESULT=success
  SCEN_ROT_RESULT=success
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  local counts
  counts="$(grep -Fc 'tested=4 caught=1 missed=2 unviable=1' "$BODY_SOURCE" || true)"
  if [[ "$counts" -ne 2 ]]; then
    FAIL_DETAIL="expected counts line exactly twice (baseline + rotating), got $counts"
    return 1
  fi
  assert_no_missing_lines || return 1
  assert_body_line "## Triage checklist (dedup is mandatory)" || return 1
  assert_body_contains '`discovered-from:rc-eba8`' || return 1
  assert_body_line "- Kill rates are informational: no threshold, no gate." || return 1
  assert_markers_present || return 1
  assert_markers_exactly "$SURVIVOR_A" "$SURVIVOR_B" || return 1
  # No mutants.toml fixture: expected legs are unverifiable, so the baseline
  # evidence counts as a gap even though a leg dir was found.
  assert_env_value INFRA_MISSING "baseline" || return 1
  local out_base
  out_base="$(env_value OUT_BASE)"
  if [[ -z "$out_base" || "$out_base" != */outcomes.json ]]; then
    FAIL_DETAIL="env OUT_BASE expected a populated path ending /outcomes.json, got '$out_base'"
    return 1
  fi
}

t_baseline_missing() {
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "## Mutants baseline: MISSING OUTCOMES (infra failure)" || return 1
  assert_body_line "## Mutants rotating" || return 1
  assert_body_line "tested=4 caught=1 missed=2 unviable=1" || return 1
  assert_env_value INFRA_MISSING baseline || return 1
}

t_fuzz_missing() {
  make_baseline_artifact "$WORK/artifacts"
  make_rotating_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "MISSING FUZZ FINDINGS (infra failure)" || return 1
  assert_env_value INFRA_MISSING "baseline fuzz" || return 1
}

t_rotation_missing() {
  make_baseline_artifact "$WORK/artifacts"
  make_outcomes "$WORK/artifacts/art-mutants-rotating/mut-wt/target-mutants/run-2026-11"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "MISSING ROTATION RATIONALE (infra failure)" || return 1
  assert_env_value INFRA_MISSING "baseline rotating" || return 1
}

t_zero_artifacts() {
  mkdir -p "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_starts_with_stamp_heading || return 1
  assert_body_line "| fuzz-deep | unknown |" || return 1
  assert_body_line "| mutants-baseline | unknown |" || return 1
  assert_body_line "| mutants-rotating | unknown |" || return 1
  assert_body_line "| verus-proof | unknown |" || return 1
  assert_body_line "| kani-proof | unknown |" || return 1
  assert_body_line "MISSING FUZZ FINDINGS (infra failure)" || return 1
  assert_body_line "## Mutants baseline: MISSING OUTCOMES (infra failure)" || return 1
  assert_body_line "## Mutants rotating: MISSING OUTCOMES (infra failure)" || return 1
  assert_body_line "MISSING VERUS SUMMARY (infra failure)" || return 1
  assert_body_line "MISSING KANI SUMMARY (infra failure)" || return 1
  assert_body_line "MISSING ROTATION RATIONALE (infra failure)" || return 1
  assert_env_value INFRA_MISSING "baseline rotating fuzz verus kani" || return 1
  assert_env_value OUT_BASE "" || return 1
  assert_env_value VERUSF "" || return 1
  assert_env_value KANIF "" || return 1
}

t_markers_preserved() {
  make_all_present "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_markers_present || return 1
  assert_markers_exactly "$SURVIVOR_A" "$SURVIVOR_B" || return 1
}

# --- per-file baseline legs (rc-adxy9) --------------------------------------

t_baseline_legs_all_present() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_JMS" "$LEG_SURV_JMS" 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  # 3 legs x (caught+missed+unviable) + one merged baseline entry.
  assert_body_line "tested=10 caught=3 missed=3 unviable=3" || return 1
  # Rotating summary is unchanged by the split.
  assert_body_line "tested=4 caught=1 missed=2 unviable=1" || return 1
  assert_no_missing_lines || return 1
  assert_markers_exactly "$LEG_SURV_SSRF" "$LEG_SURV_JMS" "$LEG_SURV_MQTT" || return 1
  assert_env_value INFRA_MISSING "" || return 1
  local out_base
  out_base="$(env_value OUT_BASE)"
  if [[ -z "$out_base" || "$out_base" != */outcomes.json ]]; then
    FAIL_DETAIL="env OUT_BASE expected a populated path ending /outcomes.json, got '$out_base'"
    return 1
  fi
}

t_baseline_legs_one_missing() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_contains "MISSING baseline leg: $LEG_JMS" || return 1
  assert_env_value INFRA_MISSING baseline || return 1
}

t_baseline_legs_partial() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_JMS" "$LEG_SURV_JMS" 143
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_contains "PARTIAL baseline leg: $LEG_JMS (run did not complete)" || return 1
  # A killed leg still contributes the survivors it flushed before dying.
  assert_body_contains "$LEG_SURV_JMS" || return 1
  assert_env_value INFRA_MISSING baseline || return 1
}

# --- retry-aware leg resolution (design D6) --------------------------------

# Two legs, opposite outcomes: rank (not recency) must pick base for A and
# retry for B. Distinct survivors prove which dir each leg merged.
t_retry_complementary_success() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT"
  # Leg A: base complete (rank 2), retry partial (rank 1) -> base.
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_BASE" 0
  make_retry_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_RETRY" 1 1
  # Leg B: base partial (rank 1), retry complete (rank 2) -> retry.
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$RETRY_B_BASE" 1
  make_retry_leg "$WORK/artifacts" "$LEG_MQTT" "$RETRY_B_RETRY" 1 0
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_not_contains "PARTIAL baseline leg" || return 1
  assert_body_not_contains "MISSING baseline leg" || return 1
  # Resolved legs only: 2 legs x 3 mutant entries + 1 unmutated baseline.
  assert_body_line "tested=7 caught=2 missed=2 unviable=2" || return 1
  assert_markers_exactly "$RETRY_A_BASE" "$RETRY_B_RETRY" || return 1
  assert_env_no_token INFRA_MISSING baseline || return 1
}

# Base and retry BOTH complete: equal rank goes to the retry. A stale-glob
# duplicate merge would show BOTH survivors, so one marker proves the choice.
t_retry_tie_goes_to_retry() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_TIE_BASE" 0
  make_retry_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_TIE_RETRY" 1 0
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_markers_exactly "$RETRY_TIE_RETRY" || return 1
  assert_body_not_contains "$RETRY_TIE_BASE" || return 1
  assert_body_not_contains "PARTIAL baseline leg" || return 1
  # RETRY_RESULT unset: the raw row defaults to unknown (never rewritten).
  assert_body_line "| mutants-baseline-retry | unknown |" || return 1
  assert_env_no_token INFRA_MISSING baseline || return 1
}

# Base partial, retry uploaded only stderr.log: rank 1 beats rank 0, so the
# base outcomes stay the evidence and the leg is PARTIAL, never MISSING.
t_retry_stderr_only_keeps_partial() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_BASE" 1
  make_retry_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_RETRY" 0 none
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_contains "PARTIAL baseline leg: $LEG_SSRF (run did not complete)" || return 1
  assert_body_not_contains "MISSING baseline leg" || return 1
  assert_body_contains "$RETRY_A_BASE" || return 1
  assert_body_not_contains "$RETRY_A_RETRY" || return 1
  assert_env_token INFRA_MISSING baseline || return 1
}

# Both attempts partial: nothing recovered, the leg stays red. Equal rank
# prefers the retry's flushed outcomes.
t_retry_unrecovered() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_BASE" 1
  make_retry_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_RETRY" 1 1
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_contains "PARTIAL baseline leg: $LEG_SSRF (run did not complete)" || return 1
  assert_markers_exactly "$RETRY_A_RETRY" || return 1
  assert_env_token INFRA_MISSING baseline || return 1
}

# No .cargo/mutants.toml in the artifacts root: expected legs are unknowable,
# so the legacy base-only merge stands and *-retry-* dirs never enter it.
# The missing matrix keeps the infra gap, without aborting the publication.
t_retry_no_config_falls_back_to_legacy() {
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_BASE" 1
  make_retry_leg "$WORK/artifacts" "$LEG_SSRF" "$RETRY_A_RETRY" 1 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_markers_exactly "$RETRY_A_BASE" || return 1
  assert_body_not_contains "$RETRY_A_RETRY" || return 1
  assert_env_value INFRA_MISSING baseline || return 1
}

# Raw job conclusions: the failed base and the retry show their own results,
# in that order — evidence recovery never rewrites the workflow conclusion.
t_retry_table_row() {
  mkdir -p "$WORK/artifacts"
  SCEN_BASE_RESULT=failure
  SCEN_RETRY_RESULT=failure
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "| mutants-baseline | failure |" || return 1
  assert_body_line "| mutants-baseline-retry | failure |" || return 1
  local following
  following="$(awk '/^\| mutants-baseline \|/ { getline; print; exit }' "$WORK/body.md")"
  if [[ "$following" != "| mutants-baseline-retry | failure |" ]]; then
    FAIL_DETAIL="retry row must directly follow the base row, got '$following'"
    return 1
  fi
}

# --- Verus formal verification (ADR-0107 Pilot 1) ---------------------------

t_verus_missing() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_JMS" "$LEG_SURV_JMS" 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "## Verus formal verification" || return 1
  assert_body_line "MISSING VERUS SUMMARY (infra failure)" || return 1
  assert_env_value INFRA_MISSING "verus" || return 1
  assert_env_value VERUSF "" || return 1
}

t_verus_proof_failure_non_infra() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_JMS" "$LEG_SURV_JMS" 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_failed_proof_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"
  SCEN_VERUS_RESULT=success
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "| verus-proof | success |" || return 1
  assert_body_line "## Verus formal verification" || return 1
  assert_body_line "status=FAIL" || return 1
  assert_body_line "verify_exit=1" || return 1
  assert_no_missing_lines || return 1
  assert_env_value INFRA_MISSING "" || return 1
}

t_verus_table_row_placement() {
  mkdir -p "$WORK/artifacts"
  SCEN_BASE_RESULT=failure
  SCEN_RETRY_RESULT=failure
  SCEN_ROT_RESULT=success
  SCEN_VERUS_RESULT=success
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  local after_base after_rot
  after_base="$(awk '/^\| mutants-baseline \|/ { getline; print; exit }' "$WORK/body.md")"
  if [[ "$after_base" != "| mutants-baseline-retry | failure |" ]]; then
    FAIL_DETAIL="retry row must directly follow mutants-baseline, got '$after_base'"
    return 1
  fi
  after_rot="$(awk '/^\| mutants-rotating \|/ { getline; print; exit }' "$WORK/body.md")"
  if [[ "$after_rot" != "| verus-proof | success |" ]]; then
    FAIL_DETAIL="verus-proof row must directly follow mutants-rotating, got '$after_rot'"
    return 1
  fi
}

# --- Kani bounded model checking (ADR-0107 Stage 0b-b) ----------------------

t_kani_missing() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_JMS" "$LEG_SURV_JMS" 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "## Kani bounded model checking" || return 1
  assert_body_line "MISSING KANI SUMMARY (infra failure)" || return 1
  assert_env_value INFRA_MISSING "kani" || return 1
  assert_env_value KANIF "" || return 1
}

t_kani_proof_failure_non_infra() {
  make_mutants_toml "$WORK/artifacts" "$LEG_SSRF" "$LEG_MQTT" "$LEG_JMS"
  make_baseline_leg "$WORK/artifacts" "$LEG_SSRF" "$LEG_SURV_SSRF" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_MQTT" "$LEG_SURV_MQTT" 0
  make_baseline_leg "$WORK/artifacts" "$LEG_JMS" "$LEG_SURV_JMS" 0
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_failed_proof_artifact "$WORK/artifacts"
  SCEN_KANI_RESULT=success
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  assert_body_line "| kani-proof | success |" || return 1
  assert_body_line "## Kani bounded model checking" || return 1
  assert_body_line "status=FAIL" || return 1
  assert_body_line "kani_exit=1" || return 1
  assert_no_missing_lines || return 1
  assert_env_value INFRA_MISSING "" || return 1
}

t_kani_table_row_placement() {
  mkdir -p "$WORK/artifacts"
  SCEN_BASE_RESULT=failure
  SCEN_RETRY_RESULT=failure
  SCEN_ROT_RESULT=success
  SCEN_VERUS_RESULT=success
  SCEN_KANI_RESULT=success
  run_body "$WORK/artifacts"
  assert_status 0 || return 1
  local after_base after_rot after_verus
  after_base="$(awk '/^\| mutants-baseline \|/ { getline; print; exit }' "$WORK/body.md")"
  if [[ "$after_base" != "| mutants-baseline-retry | failure |" ]]; then
    FAIL_DETAIL="retry row must directly follow mutants-baseline, got '$after_base'"
    return 1
  fi
  after_rot="$(awk '/^\| mutants-rotating \|/ { getline; print; exit }' "$WORK/body.md")"
  if [[ "$after_rot" != "| verus-proof | success |" ]]; then
    FAIL_DETAIL="verus-proof row must directly follow mutants-rotating, got '$after_rot'"
    return 1
  fi
  after_verus="$(awk '/^\| verus-proof \|/ { getline; print; exit }' "$WORK/body.md")"
  if [[ "$after_verus" != "| kani-proof | success |" ]]; then
    FAIL_DETAIL="kani-proof row must directly follow verus-proof, got '$after_verus'"
    return 1
  fi
}

t_malformed_present_file() {
  local dir="$WORK/artifacts/art-mutants-baseline-crates-camel-api-src-ssrf.rs/mutants.out/run-2026-11"
  mkdir -p "$dir"
  printf 'not-json{{\n' >"$dir/outcomes.json"
  run_body "$WORK/artifacts"
  assert_status 4 || return 1
  assert_stderr_contains "is not valid JSON" || return 1
}

t_unwritable_output() {
  if [[ "$(id -u)" -eq 0 ]]; then
    SKIP_DETAIL="running as root: chmod 0555 is still writable"
    return 77
  fi
  mkdir -p "$WORK/ro"
  chmod 0555 "$WORK/ro"

  set +e
  ARTIFACTS_ROOT="$WORK/artifacts" \
    OUT_BODY="$WORK/ro/body.md" \
    OUT_ENV="$WORK/env.out" \
    bash "$BODY_SCRIPT" >"$WORK/stdout.log" 2>"$WORK/stderr.log"
  STATUS=$?
  set -e

  chmod 0755 "$WORK/ro"
  assert_status 3 || return 1
  assert_stderr_contains "OUT_BODY" || return 1
  assert_stderr_contains "$WORK/ro" || return 1
}

t_usage_errors() {
  set +e
  env -u OUT_ENV \
    OUT_BODY="$WORK/body.md" \
    ARTIFACTS_ROOT="$WORK/artifacts" \
    bash "$BODY_SCRIPT" >"$WORK/stdout.log" 2>"$WORK/stderr.log"
  STATUS=$?
  set -e
  assert_status 2 || return 1
  assert_stderr_contains "OUT_ENV" || return 1
  assert_stderr_contains "required" || return 1
}

# ---------------------------------------------------------------------------
# Scenarios: publish step
# ---------------------------------------------------------------------------

# Shared prologue: run the real body script against the current fixture and
# capture its STAMP/evidence env as a subsequent workflow step would see it.
prepare_publish_env() {
  local runner_temp="$1"

  STAMP="$(env_value STAMP)"
  # Wiring check: the issue title ends with this value. If the script ever
  # stops emitting STAMP, publication must fail here rather than ship an
  # empty title suffix.
  if [[ ! "$STAMP" =~ ^[0-9]{4}-[0-9]{2}$ ]]; then
    FAIL_DETAIL="env STAMP not populated: '$STAMP'"
    return 1
  fi
  OUT_BASE="$(env_value OUT_BASE)"
  OUT_ROT="$(env_value OUT_ROT)"
  FUZZF="$(env_value FUZZF)"
  VERUSF="$(env_value VERUSF)"
  KANIF="$(env_value KANIF)"
  INFRA_MISSING="$(env_value INFRA_MISSING)"

  cp "$runner_temp/issue-body.md" "$WORK/expected-body.md"
  extract_publish_step "$WORKFLOW" "$WORK/publish-step.sh"
}

t_publish_zero_artifacts_prev_exists() {
  local runner_temp="$WORK/runner-temp"
  mkdir -p "$runner_temp" "$WORK/artifacts"
  write_gh_stub "$WORK/bin/gh"

  run_body_to "$WORK/artifacts" "$runner_temp/issue-body.md"
  assert_status 0 || return 1
  prepare_publish_env "$runner_temp" || return 1
  if [[ "$INFRA_MISSING" != "baseline rotating fuzz verus kani" ]]; then
    FAIL_DETAIL="expected INFRA_MISSING='baseline rotating fuzz verus kani', got '$INFRA_MISSING'"
    return 1
  fi

  run_publish "$runner_temp" 1 123
  assert_publish_status 0 || return 1
  assert_create_reached || return 1
  assert_create_title "assurance-monthly: $STAMP" || return 1
  assert_created_body_prefix "$WORK/expected-body.md" || return 1
  assert_created_body_contains "## Baseline survivor diff" || return 1
  assert_unexpected_empty || return 1
}

t_publish_zero_survivors_prev_exists() {
  local runner_temp="$WORK/runner-temp"
  mkdir -p "$runner_temp"
  write_gh_stub "$WORK/bin/gh"

  local leg="$WORK/artifacts/art-mutants-baseline-crates-camel-api-src-ssrf.rs"
  make_outcomes_zero_missed "$leg/mutants.out/run-2026-11"
  printf 'exit=0\n' >"$leg/exit-code"
  make_rotating_artifact "$WORK/artifacts"
  make_fuzz_artifact "$WORK/artifacts"
  make_config_artifact "$WORK/artifacts"
  make_verus_artifact "$WORK/artifacts"
  make_kani_artifact "$WORK/artifacts"

  run_body_to "$WORK/artifacts" "$runner_temp/issue-body.md"
  assert_status 0 || return 1
  BODY_SOURCE="$runner_temp/issue-body.md"
  assert_markers_present || return 1
  assert_markers_exactly || return 1
  prepare_publish_env "$runner_temp" || return 1
  # No mutants.toml fixture: expected legs unverifiable, baseline is a gap.
  assert_env_value INFRA_MISSING "baseline" || return 1

  run_publish "$runner_temp" 1 123
  assert_publish_status 0 || return 1
  assert_create_reached || return 1
  assert_create_title "assurance-monthly: $STAMP" || return 1
  assert_created_body_prefix "$WORK/expected-body.md" || return 1
  assert_unexpected_empty || return 1
}

t_publish_no_prev() {
  local runner_temp="$WORK/runner-temp"
  mkdir -p "$runner_temp"
  write_gh_stub "$WORK/bin/gh"

  make_all_present "$WORK/artifacts"

  run_body_to "$WORK/artifacts" "$runner_temp/issue-body.md"
  assert_status 0 || return 1
  prepare_publish_env "$runner_temp" || return 1

  run_publish "$runner_temp" 0
  assert_publish_status 0 || return 1
  assert_create_reached || return 1
  assert_create_title "assurance-monthly: $STAMP" || return 1
  assert_created_body_equals "$WORK/expected-body.md" || return 1
  assert_created_body_not_contains "## Baseline survivor diff" || return 1
  assert_unexpected_empty || return 1
}

# ---------------------------------------------------------------------------
# Runner
# ---------------------------------------------------------------------------

main() {
  if [[ ! -f "$BODY_SCRIPT" ]]; then
    printf 'FATAL: script under test not found: %s\n' "$BODY_SCRIPT" >&2
    exit 2
  fi
  if [[ ! -f "$WORKFLOW" ]]; then
    printf 'FATAL: workflow not found: %s\n' "$WORKFLOW" >&2
    exit 2
  fi

  local tests=(
    t_all_present
    t_baseline_missing
    t_fuzz_missing
    t_rotation_missing
    t_zero_artifacts
    t_markers_preserved
    t_baseline_legs_all_present
    t_baseline_legs_one_missing
    t_baseline_legs_partial
    t_retry_complementary_success
    t_retry_tie_goes_to_retry
    t_retry_stderr_only_keeps_partial
    t_retry_unrecovered
    t_retry_no_config_falls_back_to_legacy
    t_retry_table_row
    t_verus_missing
    t_verus_proof_failure_non_infra
    t_verus_table_row_placement
    t_kani_missing
    t_kani_proof_failure_non_infra
    t_kani_table_row_placement
    t_malformed_present_file
    t_unwritable_output
    t_usage_errors
    t_publish_zero_artifacts_prev_exists
    t_publish_zero_survivors_prev_exists
    t_publish_no_prev
  )

  local passed=0
  local failed=0
  local skipped=0
  local name rc

  for name in "${tests[@]}"; do
    WORK="$ROOT/$name"
    mkdir -p "$WORK"

    FAIL_DETAIL=""
    SKIP_DETAIL=""
    BODY_SOURCE=""
    unset SCEN_FUZZ_RESULT SCEN_BASE_RESULT SCEN_RETRY_RESULT SCEN_ROT_RESULT SCEN_VERUS_RESULT SCEN_KANI_RESULT
    unset STAMP OUT_BASE OUT_ROT FUZZF VERUSF KANIF INFRA_MISSING
    rc=0
    "$name" || rc=$?

    if [[ $rc -eq 77 ]]; then
      printf 'SKIP: %s: %s\n' "$name" "${SKIP_DETAIL:-skipped}"
      skipped=$((skipped + 1))
      continue
    fi

    if [[ $rc -eq 0 && -s "$WORK/gh-unexpected.log" ]]; then
      rc=1
      FAIL_DETAIL="unexpected gh invocation recorded: $(tr '\n' '|' <"$WORK/gh-unexpected.log")"
    fi

    if [[ $rc -eq 0 ]]; then
      printf 'PASS: %s\n' "$name"
      passed=$((passed + 1))
    else
      printf 'FAIL: %s: %s\n' "$name" "${FAIL_DETAIL:-assertion failed}"
      failed=$((failed + 1))
    fi
  done

  rm -rf "$ROOT"
  trap - EXIT

  if [[ $skipped -ne 0 ]]; then
    printf '%d skipped\n' "$skipped"
  fi
  printf '%d passed, %d failed\n' "$passed" "$failed"
  if [[ $failed -ne 0 ]]; then
    exit 1
  fi
}

main "$@"
