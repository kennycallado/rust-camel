#!/usr/bin/env bash
# trustpub-credential-helper.sh — cargo credential provider for crates.io
# trusted publishing (TrustPub OIDC) inside GitHub Actions.
#
# Cargo invokes this as:
#   <helper> --cargo-plugin
# and speaks the cargo credential protocol (JSON lines on stdio):
#   helper -> cargo : {"v":[1]}                         (protocol hello)
#   cargo  -> helper : {"v":1,"registry":{"index-url":...,"name":...},
#                       "kind":"get","operation":"read"|"publish"|...}
#   helper -> cargo : {"Ok":{"kind":"get","token":"...",
#                           "operation_independent":false,"cache":"never"}}
#
# operation_independent:false + cache:"never" force cargo to request a
# fresh token for every publish operation — combined with the backend's
# hardcoded 30-minute token expiry, a token can never straddle a publish.
#
# Registry wire format verified against rust-lang/crates-io-auth-action
# v1.0.5 (pinned SHA c6f97d42) and the crates.io backend controller
# (src/controllers/trustpub/tokens/exchange/mod.rs):
#   mint:     GET $ACTIONS_ID_TOKEN_REQUEST_URL&audience=crates.io
#             Authorization: Bearer $ACTIONS_ID_TOKEN_REQUEST_TOKEN
#             -> {"value": "<jwt>"}
#   exchange: POST https://crates.io/api/v1/trusted_publishing/tokens
#             Content-Type: application/json
#             body: {"jwt": "<jwt>"}
#             -> {"token": "<registry token>"}   (30-minute expiry)
#
# FAIL-CLOSED: any failure exits nonzero without a valid stdout
# response. Token values are never written to stderr and never logged.
# TRANSIENT-POLICY (rc-8u0m2): the token acquisition (OIDC mint + trustpub
# exchange) is retried up to 3 times with short backoff on transport errors,
# HTTP 5xx, or an empty/undeserializable body; a 4xx is never retried.

set -euo pipefail

readonly AUDIENCE='crates.io'
readonly EXCHANGE_URL='https://crates.io/api/v1/trusted_publishing/tokens'
readonly USER_AGENT='rust-camel-trustpub-credential-helper/1.0.0 (+https://github.com/kennycallado/rust-camel)'

log() { printf '[trustpub-credential-helper] %s\n' "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }

[ "${1:-}" = '--cargo-plugin' ] || die "must be invoked by cargo with --cargo-plugin (got: '${1:-<none>}')"

: "${ACTIONS_ID_TOKEN_REQUEST_URL:?ACTIONS_ID_TOKEN_REQUEST_URL unset — job needs id-token: write}"
: "${ACTIONS_ID_TOKEN_REQUEST_TOKEN:?ACTIONS_ID_TOKEN_REQUEST_TOKEN unset — job needs id-token: write}"

command -v curl >/dev/null 2>&1 || die 'curl not found'
command -v jq >/dev/null 2>&1 || die 'jq not found'

# 1. Protocol hello — cargo waits for this line before sending the request.
printf '{"v":[1]}\n'

# 2. Read exactly one credential request line.
IFS= read -r request || die 'no credential request received on stdin'
kind="$(printf '%s' "$request" | jq -r '.kind // empty')"
[ "$kind" = 'get' ] || die "unsupported credential request kind '${kind:-<none>}' (helper is get-only)"
index_url="$(printf '%s' "$request" | jq -r '.registry["index-url"] // empty')"
case "$index_url" in
  *crates.io-index*|*index.crates.io*) ;; # crates.io (git or sparse index)
  *) die "refusing non-crates.io registry '${index_url:-<none>}'" ;;
esac

mint_url="${ACTIONS_ID_TOKEN_REQUEST_URL}"
case "$mint_url" in
  *\?*) mint_url="${mint_url}&audience=${AUDIENCE}" ;;
  *) mint_url="${mint_url}?audience=${AUDIENCE}" ;;
esac

# 3. Acquire the token with retries on transient failures (rc-8u0m2): during
#    the v0.71.0 release a single gateway 504 on the token exchange aborted
#    the whole publish. 3 attempts, short backoff (2s, then 5s). A 4xx is
#    FINAL — the server rejected the request itself (bad token, bad
#    audience), and retrying would only turn an auth failure into a slow
#    one. The battery shortens the backoff through TRUSTPUB_RETRY_DELAYS;
#    production defaults to "2 5".
readonly RETRY_ATTEMPTS=3
readonly RETRY_DELAYS_DEFAULT='2 5'
read -r -a RETRY_DELAYS <<<"${TRUSTPUB_RETRY_DELAYS:-$RETRY_DELAYS_DEFAULT}"

# run_with_retries <label> <fetch-fn>: call <fetch-fn> up to $RETRY_ATTEMPTS
# times. On success <fetch-fn> sets RESP_FIELD and returns 0. On failure it
# returns 1 and must set:
#   RESP_RETRYABLE=1  transient — transport error, HTTP 5xx, or an
#                     empty/undeserializable body (worth another attempt)
#   RESP_RETRYABLE=0  final — HTTP 4xx (never retried)
#   RESP_DETAIL       human-readable reason naming the HTTP status
run_with_retries() {
  local label="$1" fn="$2" attempt=1 delay
  while :; do
    RESP_RETRYABLE=0
    RESP_DETAIL=''
    RESP_FIELD=''
    if "$fn"; then
      return 0
    fi
    if [ "$attempt" -ge "$RETRY_ATTEMPTS" ] || [ "$RESP_RETRYABLE" != 1 ]; then
      log "ERROR: ${label} failed after attempt ${attempt}/${RETRY_ATTEMPTS} (${RESP_DETAIL})"
      return 1
    fi
    delay="${RETRY_DELAYS[$((attempt - 1))]:-0}"
    log "${label}: transient failure (attempt ${attempt}/${RETRY_ATTEMPTS}, ${RESP_DETAIL}); retrying in ${delay}s"
    sleep "$delay"
    attempt=$((attempt + 1))
  done
}

# classify_response <curl-output> <token-jq-filter>: shared classifier for
# the two calls below. Splits curl's `--write-out '\n%{http_code}'` output,
# applies the transient-vs-final policy, and extracts the token field into
# RESP_FIELD. Returns 0 only on a usable 2xx body.
classify_response() {
  local out="$1" filter="$2" field code body detail
  code="${out##*$'\n'}"
  body="${out%$'\n'*}"
  case "$code" in
    2*) ;;
    4*)
      detail="$(printf '%s' "$body" | jq -r '.errors[0].detail // empty' 2>/dev/null || true)"
      RESP_DETAIL="HTTP ${code:-none}${detail:+: $detail}"
      return 1
      ;;
    *)
      RESP_RETRYABLE=1
      RESP_DETAIL="HTTP ${code:-none} (server or gateway error)"
      return 1
      ;;
  esac
  field="$(printf '%s' "$body" | jq -r "${filter} // empty" 2>/dev/null || true)"
  [ -n "$field" ] || {
    RESP_RETRYABLE=1
    RESP_DETAIL='empty or undeserializable response body'
    return 1
  }
  RESP_FIELD="$field"
}

# mint_jwt — GET the job-scoped OIDC JWT for audience crates.io. The bearer
# credential is passed via a curl --config stream, not argv (argv is
# world-readable through /proc on shared runners).
mint_jwt() {
  local out
  if ! out="$(curl --silent --show-error --max-time 30 --config - \
    --request GET "$mint_url" --write-out '\n%{http_code}' <<EOF
header = "Authorization: Bearer ${ACTIONS_ID_TOKEN_REQUEST_TOKEN}"
EOF
  )"; then
    RESP_RETRYABLE=1
    RESP_DETAIL='transport error'
    return 1
  fi
  classify_response "$out" '.value'
}

# exchange_jwt — POST the JWT for a short-lived crates.io registry token.
# Secrets travel via stdin only (jq -Rs / --data-binary @-). On HTTP failure
# the server-authored error detail (if any) is surfaced in RESP_DETAIL —
# error bodies never contain the token, and we never print a success body
# outside RESP_FIELD.
exchange_jwt() {
  local out exchange_body
  exchange_body="$(printf '%s' "$jwt" | jq -Rs '{jwt: .}')"
  if ! out="$(printf '%s' "$exchange_body" | curl --silent --show-error --max-time 30 \
    --header "Content-Type: application/json" \
    --header "User-Agent: ${USER_AGENT}" \
    --request POST --data-binary @- --write-out '\n%{http_code}' "$EXCHANGE_URL")"; then
    RESP_RETRYABLE=1
    RESP_DETAIL='transport error'
    return 1
  fi
  classify_response "$out" '.token'
}

run_with_retries 'OIDC JWT request' mint_jwt || exit 1
jwt="$RESP_FIELD"

run_with_retries 'crates.io trustpub exchange' exchange_jwt || exit 1
token="$RESP_FIELD"

# 4. Emit the credential response for cargo — stdout ONLY, via stdin
#    (not argv). operation_independent:false + cache:"never" => cargo
#    must request a fresh token for every publish operation.
#    jq -c is LOAD-BEARING: without it jq pretty-prints multi-line and
#    cargo's single read_line gets a bare `{` — "failed to deserialize
#    response". Verified against cargo 1.98.1 credential/process.rs.
printf '%s' "$token" | jq -cRs '{Ok: {kind: "get", token: ., operation_independent: false, cache: "never"}}'
