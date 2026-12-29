#!/usr/bin/env bash
# shellcheck shell=bash
#
# assurance-report-body.sh — build the monthly assurance issue body offline.
#
# Why this exists (bd rc-g3nls, monthly run 41999707610):
# The "Build issue body" step in .github/workflows/assurance-monthly.yml ran a
# bare `find` under `set -euo pipefail`. When download-artifact produced no
# `art-*` directory, `find` exited non-zero on the missing path and killed the
# step before the infra guard or `gh issue create` ran — so a total
# infrastructure failure produced no issue at all and the durable alarm never
# fired. This script makes body construction offline, testable, and impossible
# to kill with missing evidence: every lookup is non-fatal, missing artifacts
# render explicit `MISSING ... (infra failure)` sections and are reported
# through INFRA_MISSING in the env file. Only real errors (unusable output
# paths, malformed present JSON) exit non-zero.
#
# Usage: OUT_BODY=<path> OUT_ENV=<path> [ARTIFACTS_ROOT=<dir>] \
#          bash scripts/assurance-report-body.sh
#
# Env knobs (defaults in parentheses):
#   ARTIFACTS_ROOT  (.)    root where download-artifact placed art-* dirs
#   FUZZ_RESULT     (unknown)
#   BASE_RESULT     (unknown)
#   RETRY_RESULT    (unknown)
#   ROT_RESULT      (unknown)
#   VERUS_RESULT    (unknown)
#   KANI_RESULT     (unknown)
#   FUZZ_SECS       (900)
#   OUT_BODY        (required) issue body output path (overwritten)
#   OUT_ENV         (required) env file, appended (GITHUB_ENV semantics)

set -euo pipefail

ARTIFACTS_ROOT="${ARTIFACTS_ROOT:-.}"
FUZZ_RESULT="${FUZZ_RESULT:-unknown}"
BASE_RESULT="${BASE_RESULT:-unknown}"
RETRY_RESULT="${RETRY_RESULT:-unknown}"
ROT_RESULT="${ROT_RESULT:-unknown}"
VERUS_RESULT="${VERUS_RESULT:-unknown}"
KANI_RESULT="${KANI_RESULT:-unknown}"
FUZZ_SECS="${FUZZ_SECS:-900}"

if [[ -z "${OUT_BODY:-}" || -z "${OUT_ENV:-}" ]]; then
  printf 'ERROR: OUT_BODY and OUT_ENV are required\n' >&2
  printf 'Usage: OUT_BODY=<path> OUT_ENV=<path> bash %s\n' "$(basename "$0")" >&2
  exit 2
fi

# Refuse to run when the requested output cannot be written: a body that is
# silently dropped is the failure mode this script exists to prevent.
require_writable_target() {
  local var_name="$1" path="$2" parent
  parent="$(dirname -- "$path")"
  if [[ ! -d "$parent" ]]; then
    printf "ERROR: %s parent directory '%s' does not exist (target '%s')\n" \
      "$var_name" "$parent" "$path" >&2
    exit 3
  fi
  if [[ ! -w "$parent" ]]; then
    printf "ERROR: %s parent directory '%s' is not writable (target '%s')\n" \
      "$var_name" "$parent" "$path" >&2
    exit 3
  fi
  if [[ -e "$path" ]] && { [[ -d "$path" ]] || [[ ! -w "$path" ]]; }; then
    printf "ERROR: %s target '%s' is not writable\n" "$var_name" "$path" >&2
    exit 3
  fi
}

require_writable_target OUT_BODY "$OUT_BODY"
require_writable_target OUT_ENV "$OUT_ENV"

# Evidence lookup — NEVER fatal. upload-artifact preserves the least common
# ancestor of its path list (baseline: mutants.out/...; rotating:
# mut-wt/target-mutants/...), so resolve by filename, never by flat path
# (post-mortem of run 33984285881 report). A missing directory yields an empty
# value through `|| true`, never an abort (bd rc-g3nls).
find_artifact() {
  local dir="$1" name="$2"
  find "$ARTIFACTS_ROOT/$dir" -name "$name" -print -quit 2>/dev/null || true
}

RATIONALE="$(find_artifact art-mutants-rotating rotation-rationale.txt)"

# jq wrapper for present artifacts. Missing evidence is handled by callers;
# a file that exists but cannot be parsed is a real error (exit 4).
jq_q() {
  local filter="$1" file="$2" out
  if ! out="$(jq -r "$filter" "$file" 2>/dev/null)"; then
    printf 'ERROR: %s is not valid JSON — regenerate the artifact (real error, not missing evidence)\n' \
      "$file" >&2
    exit 4
  fi
  if [[ -n "$out" ]]; then
    printf '%s\n' "$out"
  fi
  return 0
}

is_present() {
  [[ -n "$1" && -f "$1" ]]
}

# rc-adxy9: baseline split per file — presence alone lies (a SIGTERM'd run
# flushes parseable-but-partial outcomes); exit-code=0 is the evidence bar.
# Expected legs come from .cargo/mutants.toml's examine_globs (the matrix the
# workflow emitted) and are read BEFORE the merge: with a known matrix the
# resolver below picks ONE dir per leg, without it the legacy glob merge is
# the only option.
expected_legs="$(python3 -c "import tomllib; print('\n'.join(tomllib.load(open('$ARTIFACTS_ROOT/.cargo/mutants.toml','rb'))['examine_globs']))" 2>/dev/null || true)"

# Retry-aware evidence resolution (design D5/D6). After a base failure the
# job-level retry re-runs EVERY leg, so one leg can have two candidate dirs:
# art-mutants-baseline-<slug> (base) and art-mutants-baseline-retry-<slug>
# (retry), slug = glob with '/' -> '-'. A flat glob over both would
# double-count the leg and the base `exit=1` record would flag PARTIAL
# forever. Rank each candidate by evidence, never by recency:
#   2 = complete  outcomes.json present AND exit-code record exactly `exit=0`
#   1 = partial   outcomes.json present, record missing or non-zero (a
#                 SIGTERM'd run flushes parseable-but-partial outcomes)
#   0 = absent    no outcomes at all
# The highest rank wins; retry wins ties WITHIN a rank (a re-run that
# completed is the fresher complete evidence). Keeping the survivor dir at
# rank 0 below rank 1 is what keeps the base-partial-vs-retry-stderr-only
# case honest: a completeness-only rule would discard the only outcomes file
# and misreport MISSING where the truth is PARTIAL.

# Single source of the design-D6 completeness rule: a leg dir is complete
# only when it holds outcomes.json AND its exit-code record is exactly
# `exit=0`. Both the rank-2 arm in leg_rank and the evidence bar's PARTIAL
# check call this, so the merged evidence and the printed verdict can never
# disagree.
dir_is_complete() {
  local dir="$1" out rec
  out="$(find_artifact "$dir" outcomes.json)"
  if ! is_present "$out"; then
    return 1
  fi
  rec="$(find_artifact "$dir" exit-code)"
  if is_present "$rec" && [[ "$(cat "$rec")" == "exit=0" ]]; then
    return 0
  fi
  return 1
}

leg_rank() {
  local dir="$1" out
  out="$(find_artifact "$dir" outcomes.json)"
  if ! is_present "$out"; then
    printf '0'
    return 0
  fi
  if dir_is_complete "$dir"; then
    printf '2'
  else
    printf '1'
  fi
}

# Winning candidate dir name for one expected glob; prints nothing when no
# candidate has outcomes (the evidence bar then reports the leg MISSING).
resolve_leg_dir() {
  local glob="$1" slug base retry rank_base rank_retry
  slug="${glob//\//-}"
  base="art-mutants-baseline-$slug"
  retry="art-mutants-baseline-retry-$slug"
  rank_base="$(leg_rank "$base")"
  rank_retry="$(leg_rank "$retry")"
  if [[ "$rank_retry" -gt 0 && "$rank_retry" -ge "$rank_base" ]]; then
    printf '%s\n' "$retry"
  elif [[ "$rank_base" -gt 0 ]]; then
    printf '%s\n' "$base"
  fi
}

# Legs resolve by NAME under art-mutants-baseline-<slug>/. A missing dir
# yields an empty list; an empty list is never passed to jq -s (it would read
# stdin). Two modes, both merged through BASELINE_MERGE_FILTER below:
#   ranked (expected list known)  — one dir per expected glob, retry-aware;
#                                   a candidate dir whose glob is NOT in
#                                   examine_globs is stale (the matrix no
#                                   longer emits it) and is ignored.
#   legacy (no readable .cargo/mutants.toml) — every art-mutants-baseline-*/
#                                   dir with outcomes.json, EXCLUDING
#                                   *-retry-* dirs: retry evidence without a
#                                   leg config cannot be attributed to a
#                                   glob and would merge as a second leg.
#                                   baseline_gaps stays set (the matrix is
#                                   unverifiable, so the infra gap stands),
#                                   and the malformed-JSON exit-4 path stays
#                                   reachable on every merged file.
# shellcheck disable=SC2016 # $o is jq syntax, not a bash expression.
BASELINE_MERGE_FILTER='[.[].outcomes[]] as $o | ([$o[] | select(.scenario == "Baseline")] | .[0]) as $b | {outcomes: ([$o[] | select(.scenario != "Baseline")] + (if $b != null then [$b] else [] end))}'
baseline_legs=()
declare -A resolved_dir_by_slug=()
if [[ -n "$expected_legs" ]]; then
  while IFS= read -r g; do
    d="$(resolve_leg_dir "$g")"
    if [[ -n "$d" ]]; then
      resolved_dir_by_slug["${g//\//-}"]="$d"
      baseline_legs+=("$(find_artifact "$d" outcomes.json)")
    fi
  done <<<"$expected_legs"
else
  for d in "$ARTIFACTS_ROOT"/art-mutants-baseline-*/; do
    [[ -d "$d" ]] || continue
    dname="${d#"$ARTIFACTS_ROOT"/}"
    dname="${dname%/}"
    if [[ "$dname" == *-retry-* ]]; then
      continue
    fi
    out="$(find_artifact "$dname" outcomes.json)"
    if is_present "$out"; then
      baseline_legs+=("$out")
    fi
  done
fi
BASE_DOC=""
if [[ ${#baseline_legs[@]} -ne 0 ]]; then
  OUT_BASE="${baseline_legs[0]}"
  for f in "${baseline_legs[@]}"; do
    jq_q '.' "$f" >/dev/null
  done
  BASE_DOC="$(mktemp)" || exit 4
  trap 'rm -f "$BASE_DOC"' EXIT
  jq -s "$BASELINE_MERGE_FILTER" "${baseline_legs[@]}" >"$BASE_DOC"
else
  OUT_BASE=""
fi

OUT_ROT="$(find_artifact art-mutants-rotating outcomes.json)"
FUZZF="$(find_artifact art-fuzz-deep fuzz-findings.txt)"
VERUSF="$(find_artifact art-verus-proof verus-summary.txt)"
KANIF="$(find_artifact art-kani-proof kani-summary.txt)"

STAMP="$(date -u +%Y-%m)"

# --- Body -------------------------------------------------------------------
{
  printf '# assurance-monthly: %s\n' "$STAMP"
  printf '\n'
  printf 'Generated work order. bd stays the tracker — file follow-ups there.\n'
  printf '\n'
  printf '## Tool jobs\n'
  printf '\n'
  printf '| job | result |\n'
  printf '|---|---|\n'
  printf '| fuzz-deep | %s |\n' "$FUZZ_RESULT"
  # Results stay RAW (design D6): the failed base job and the retry job each
  # show their own GitHub conclusion; evidence recovery below never rewrites
  # them. A failed retry therefore stays visible even when its evidence won.
  printf '| mutants-baseline | %s |\n' "$BASE_RESULT"
  printf '| mutants-baseline-retry | %s |\n' "$RETRY_RESULT"
  printf '| mutants-rotating | %s |\n' "$ROT_RESULT"
  printf '| verus-proof | %s |\n' "$VERUS_RESULT"
  printf '| kani-proof | %s |\n' "$KANI_RESULT"
  printf '\n'
  printf 'failure here means infrastructure, not findings.\n'
  printf '## Fuzz deep (target matrix, %ss each)\n' "$FUZZ_SECS"
  printf '\n'
  printf '```\n'
  if is_present "$FUZZF"; then
    cat "$FUZZF"
  else
    printf 'MISSING FUZZ FINDINGS (infra failure)\n'
  fi
  printf '```\n'
  printf '\n'
  baseline_gaps=""
  for pair in "baseline:${BASE_DOC}" "rotating:${OUT_ROT}"; do
    name="${pair%%:*}"
    f="${pair#*:}"
    # No leg doc, or no examine_globs to verify the matrix against: the
    # baseline can never be considered complete evidence.
    if [[ "$name" == baseline ]]; then
      if [[ -z "$OUT_BASE" || -z "$expected_legs" ]]; then
        baseline_gaps=1
      fi
    fi
    if ! is_present "$f"; then
      printf '## Mutants %s: MISSING OUTCOMES (infra failure)\n' "$name"
      printf '\n'
      if [[ "$name" == baseline && -n "$expected_legs" ]]; then
        while IFS= read -r g; do
          printf 'MISSING baseline leg: %s\n' "$g"
        done <<<"$expected_legs"
      fi
      continue
    fi
    printf '## Mutants %s\n' "$name"
    printf '\n'
    tested="$(jq_q '.outcomes | length' "$f")"
    caught="$(jq_q '[.outcomes[] | select(.summary=="CaughtMutant")] | length' "$f")"
    missed="$(jq_q '[.outcomes[] | select(.summary=="MissedMutant")] | length' "$f")"
    unviable="$(jq_q '[.outcomes[] | select(.summary=="UnviableMutant")] | length' "$f")"
    printf 'tested=%s caught=%s missed=%s unviable=%s\n' \
      "$tested" "$caught" "$missed" "$unviable"
    printf '\n'
    printf '```\n'
    # .name is self-contained ("file:line: mutation") — avoids null-line
    # duplication from separately joined fields.
    jq_q '.outcomes[] | select(.summary=="MissedMutant")
      | .scenario.Mutant.name' "$f" | sort -u
    printf '```\n'
    printf '\n'
    # Evidence bar per expected leg: no resolved dir = MISSING, resolved dir
    # without an `exit=0` record = PARTIAL (a SIGTERM'd run flushes parseable
    # outcomes). Resolution already preferred the retry on equal-or-higher
    # rank, so this loop judges the ONE dir whose evidence the merge used —
    # a retry that died before flushing never hides the base outcomes.
    if [[ "$name" == baseline && -n "$expected_legs" ]]; then
      while IFS= read -r g; do
        slug="${g//\//-}"
        ldir="${resolved_dir_by_slug[$slug]:-}"
        if [[ -z "$ldir" ]]; then
          printf 'MISSING baseline leg: %s\n' "$g"
          baseline_gaps=1
        else
          # PARTIAL is the negation of the SAME predicate leg_rank used for
          # rank 2 — keep one rule so the printed verdict matches the merge.
          if ! dir_is_complete "$ldir"; then
            printf 'PARTIAL baseline leg: %s (run did not complete)\n' "$g"
            baseline_gaps=1
          fi
        fi
      done <<<"$expected_legs"
    fi
  done
  printf '## Verus formal verification\n'
  printf '\n'
  printf '```\n'
  if is_present "$VERUSF"; then
    cat "$VERUSF"
  else
    printf 'MISSING VERUS SUMMARY (infra failure)\n'
  fi
  printf '```\n'
  printf '\n'
  printf '## Kani bounded model checking\n'
  printf '\n'
  printf '```\n'
  if is_present "$KANIF"; then
    cat "$KANIF"
  else
    printf 'MISSING KANI SUMMARY (infra failure)\n'
  fi
  printf '```\n'
  printf '\n'
  # Literal backticks in this block are intentional: single-quoted format
  # strings keep bash from command-substituting them.
  printf '%s\n' '## Triage checklist (dedup is mandatory)'
  printf '\n'
  printf '%s\n' '- bd create ONLY for survivors NOT already tracked — check the'
  printf '%s\n' '  existing `discovered-from:rc-eba8` bds first (rc-tb93, rc-kkwh,'
  printf '%s\n' '  rc-j5zp, rc-jtsw, rc-6f62, rc-ldvm, rc-e83t, rc-blcy, rc-xv4e).'
  printf '%s\n' '- Fuzz crashes: promote minimized inputs as committed #[test]s,'
  printf '%s\n' '  never raw corpus blobs; `bd create -t bug` ranked by exposure.'
  printf '%s\n' '- Kill rates are informational: no threshold, no gate.'
  printf '\n'
  printf '## Rotation\n'
  printf '\n'
  printf '```\n'
  if is_present "$RATIONALE"; then
    cat "$RATIONALE"
  else
    printf 'MISSING ROTATION RATIONALE (infra failure)\n'
  fi
  printf '```\n'
  printf '\n'
  printf '%s\n' 'Next window: minimal PR editing `.github/assurance-monthly.json`'
  printf '%s\n' '(mutants_rotating_file from next_candidates + rotate rotated_on).'
  config_file="$ARTIFACTS_ROOT/.github/assurance-monthly.json"
  if [[ -f "$config_file" && -r "$config_file" ]]; then
    candidates="$(jq_q '.next_candidates | join(", ")' "$config_file")"
    printf 'Candidates: %s\n' "$candidates"
  else
    printf 'Candidates: (no .github/assurance-monthly.json — rotation config unreadable)\n'
  fi
} > "$OUT_BODY"

# Machine-readable survivor set for NEXT month's diff, between HTML comment
# markers (robust to markdown renderers). Same .name form as the display block
# so diffs are stable.
{
  printf '<!--baseline-data-start-->\n'
  if is_present "$BASE_DOC"; then
    jq_q '.outcomes[] | select(.summary=="MissedMutant")
      | .scenario.Mutant.name' "$BASE_DOC" | sort -u
  fi
  printf '<!--baseline-data-end-->\n'
} >> "$OUT_BODY"

# --- Env file (subsequent-step semantics) -----------------------------------
# rotating is evidence as a unit: outcomes *and* rationale.
INFRA_MISSING=""
if [[ -z "$OUT_BASE" || -n "${baseline_gaps:-}" ]]; then
  INFRA_MISSING="${INFRA_MISSING:+$INFRA_MISSING }baseline"
fi
if ! is_present "$OUT_ROT" || ! is_present "$RATIONALE"; then
  INFRA_MISSING="${INFRA_MISSING:+$INFRA_MISSING }rotating"
fi
if ! is_present "$FUZZF"; then
  INFRA_MISSING="${INFRA_MISSING:+$INFRA_MISSING }fuzz"
fi
if ! is_present "$VERUSF"; then
  INFRA_MISSING="${INFRA_MISSING:+$INFRA_MISSING }verus"
fi
if ! is_present "$KANIF"; then
  INFRA_MISSING="${INFRA_MISSING:+$INFRA_MISSING }kani"
fi

{
  printf 'OUT_BASE=%s\n' "$OUT_BASE"
  printf 'OUT_ROT=%s\n' "$OUT_ROT"
  printf 'FUZZF=%s\n' "$FUZZF"
  printf 'VERUSF=%s\n' "$VERUSF"
  printf 'KANIF=%s\n' "$KANIF"
  printf 'STAMP=%s\n' "$STAMP"
  printf 'INFRA_MISSING=%s\n' "$INFRA_MISSING"
} >> "$OUT_ENV"
