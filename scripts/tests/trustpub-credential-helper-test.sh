#!/usr/bin/env bash
# shellcheck shell=bash
#
# trustpub-credential-helper-test.sh — offline stub battery for
# scripts/trustpub-credential-helper.sh (bd rc-8u0m2, rc-c9jdw, mission 662).
#
# No network: a stub `curl` on PATH answers per scenario files. It emulates
# both calls the helper makes — the OIDC mint (GET ...audience=crates.io) and
# the trustpub exchange (POST .../trusted_publishing/tokens) — including
# curl's `--fail` behavior (exit 22, no stdout, stderr note), so the battery
# reproduces the v0.71.0 release failure against the pre-retry helper: one
# 504 on the mint call aborted the whole publish (run 46453780837).
#
# The helper's production backoff (2s, 5s) is shortened to zero through
# TRUSTPUB_RETRY_DELAYS="0 0" so the battery runs in milliseconds; the
# production default is exercised by the helper itself, not here.
#
# Usage: bash scripts/tests/trustpub-credential-helper-test.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
HELPER="$REPO_ROOT/scripts/trustpub-credential-helper.sh"

ROOT="$(mktemp -d)"
trap 'rm -rf "$ROOT"' EXIT

WORK=""
FAIL_DETAIL=""

assert_eq() {
  local got="$1" want="$2" what="$3"
  if [[ "$got" != "$want" ]]; then
    FAIL_DETAIL="$what: got [$got], want [$want]"
    return 1
  fi
}

assert_contains() {
  local file="$1" needle="$2" what="$3"
  if ! grep -qF -- "$needle" "$file"; then
    FAIL_DETAIL="$what: missing [$needle]"
    return 1
  fi
}

# One shared stub; STUB_DIR (set by run_helper) selects the scenario files.
write_stub_curl() {
  cat >"$ROOT/stub-curl" <<'STUB'
#!/usr/bin/env bash
# Offline curl stub — emulates the two calls trustpub-credential-helper.sh
# makes (OIDC mint / trustpub exchange), including --fail semantics
# (exit 22, empty stdout, stderr note).
set -u
: "${STUB_DIR:?STUB_DIR unset}"
cat >/dev/null # drain stdin (curl --config stream / --data-binary @- body)
url=''
fail_mode=0
have_wout=0
for a in "$@"; do
  case "$a" in
    --fail) fail_mode=1 ;;
    --write-out) have_wout=1 ;;
    http*) url="$a" ;;
  esac
done
# emit <body> <code>: real curl appends the --write-out code line only when
# --write-out was passed; otherwise stdout is the body alone.
emit() {
  if (( have_wout )); then
    printf '%s\n%s' "$1" "$2"
  else
    printf '%s' "$1"
  fi
}
case "$url" in
  *audience=*) phase=mint ;;
  *trusted_publishing/tokens*) phase=exchange ;;
  *)
    printf 'stub-curl: unhandled URL [%s]\n' "$url" >&2
    exit 6
    ;;
esac
n="$(cat "$STUB_DIR/$phase-calls" 2>/dev/null || true)"
n=$(( ${n:-0} + 1 ))
printf '%s\n' "$n" >"$STUB_DIR/$phase-calls"
if [[ "$phase" == mint ]]; then
  fail_first="$(cat "$STUB_DIR/mint-fail-first")"
  code="$(cat "$STUB_DIR/mint-code")"
  if (( n <= fail_first )); then
    if (( fail_mode )); then
      printf 'curl: (22) The requested URL returned error: %s\n' "$code" >&2
      exit 22
    fi
    emit '' "$code" # empty body (+ --write-out code line when requested)
    exit 0
  fi
  emit '{"value":"stub-oidc-jwt"}' 200
  exit 0
fi
emit '{"token":"stub-registry-token"}' 200
STUB
  chmod +x "$ROOT/stub-curl"
}

# new_scenario <id> <mint-fail-first> <mint-code>
# The stub answers <mint-code> for the first <mint-fail-first> mint calls,
# then a valid mint body. The exchange call always succeeds (200 + token).
new_scenario() {
  local id="$1" fail_first="$2" code="$3"
  WORK="$ROOT/$id"
  mkdir -p "$WORK/bin"
  : >"$WORK/mint-calls"
  : >"$WORK/exchange-calls"
  printf '%s\n' "$fail_first" >"$WORK/mint-fail-first"
  printf '%s\n' "$code" >"$WORK/mint-code"
  ln -s "$ROOT/stub-curl" "$WORK/bin/curl"
}

# run_helper — invoke the production helper against the current scenario.
run_helper() {
  STUB_DIR="$WORK" \
    PATH="$WORK/bin:$PATH" \
    TRUSTPUB_RETRY_DELAYS="0 0" \
    ACTIONS_ID_TOKEN_REQUEST_URL='https://stub.local/oidc' \
    ACTIONS_ID_TOKEN_REQUEST_TOKEN='stub-actions-token' \
    bash "$HELPER" --cargo-plugin \
    >"$WORK/out.log" 2>"$WORK/err.log" <<'REQ'
{"v":1,"registry":{"index-url":"https://index.crates.io/"},"kind":"get","operation":"publish"}
REQ
}

t_helper_retries_on_a_5xx_exchange() {
  new_scenario 5xx-retry 2 504
  local rc=0
  run_helper || rc=$?
  assert_eq "$rc" "0" "helper should succeed after 2 x 504 on the mint call" || return 1
  assert_eq "$(cat "$WORK/mint-calls")" "3" "mint attempts (504, 504, then token)" || return 1
  assert_eq "$(cat "$WORK/exchange-calls")" "1" "exchange attempts" || return 1
  assert_contains "$WORK/out.log" '"token":"stub-registry-token"' "Ok envelope carries the exchange token" || return 1
  assert_contains "$WORK/err.log" "attempt 1/3" "stderr should log the transient attempts" || return 1
  assert_contains "$WORK/err.log" "HTTP 504" "stderr should name the HTTP status" || return 1
}

t_helper_does_not_retry_a_4xx() {
  new_scenario 4xx-final 99 403
  local rc=0
  run_helper || rc=$?
  if [[ "$rc" -eq 0 ]]; then
    FAIL_DETAIL="helper should fail when the mint call answers 403"
    return 1
  fi
  assert_eq "$(cat "$WORK/mint-calls")" "1" "exactly one attempt (a 4xx is final)" || return 1
  assert_contains "$WORK/err.log" "HTTP 403" "failure message should name the HTTP status" || return 1
  assert_contains "$WORK/err.log" "attempt 1/3" "failure message should name the attempt count" || return 1
}

t_helper_prints_only_the_token_on_success() {
  new_scenario ok 0 504
  local rc=0
  run_helper || rc=$?
  assert_eq "$rc" "0" "helper should succeed with no failures" || return 1
  assert_eq "$(wc -l <"$WORK/out.log" | tr -d '[:space:]')" "2" "stdout is exactly the protocol hello + Ok envelope" || return 1
  assert_eq "$(sed -n '1p' "$WORK/out.log")" '{"v":[1]}' "first stdout line is the protocol hello" || return 1
  assert_eq "$(sed -n '2p' "$WORK/out.log" | jq -r '.Ok.kind')" "get" "Ok envelope kind" || return 1
  assert_eq "$(sed -n '2p' "$WORK/out.log" | jq -r '.Ok.token')" "stub-registry-token" "stdout token" || return 1
  if [[ "$(grep -c 'stub-registry-token' "$WORK/out.log" || true)" -ne 1 ]]; then
    FAIL_DETAIL="token leaked outside the Ok envelope"
    return 1
  fi
}

main() {
  write_stub_curl
  local tests=(
    t_helper_retries_on_a_5xx_exchange
    t_helper_does_not_retry_a_4xx
    t_helper_prints_only_the_token_on_success
  )
  local passed=0 failed=0 name rc
  for name in "${tests[@]}"; do
    FAIL_DETAIL=""
    rc=0
    "$name" || rc=$?
    if [[ "$rc" -eq 0 ]]; then
      printf 'PASS: %s\n' "$name"
      passed=$((passed + 1))
    else
      printf 'FAIL: %s: %s\n' "$name" "${FAIL_DETAIL:-assertion failed}"
      failed=$((failed + 1))
    fi
  done
  printf '%d passed, %d failed\n' "$passed" "$failed"
  [[ "$failed" -eq 0 ]]
}

main "$@"
