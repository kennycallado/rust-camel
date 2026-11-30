#!/usr/bin/env bash
# Offline tests for .github/scripts/apt-install.sh.
#
# Stubs apt-get, sudo and sleep on PATH: no network, no root, no real
# backoff. Cases:
#   apt_install_retries_on_transient_dns_failure
#   apt_install_fails_after_three_attempts
#   no_workflow_calls_apt_get_directly
set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=$(cd -- "$SCRIPT_DIR/../.." && pwd)
APT_INSTALL="$SCRIPT_DIR/apt-install.sh"

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

failures=0
pass() { echo "PASS $1"; }
fail() { echo "FAIL $1: $2" >&2; failures=$((failures + 1)); }

# make_stubs <dir>: apt-get update succeeds; apt-get install fails with the
# DNS message for the first STUB_INSTALL_FAILURES calls, then succeeds.
# The install call count lands in <dir>/install-count, sleep args in
# <dir>/sleep-args.
make_stubs() {
    local dir=$1
    mkdir -p "$dir"
    cat > "$dir/apt-get" <<'STUB'
#!/usr/bin/env bash
if [[ ${1:-} == "install" ]]; then
    count_file="$STUB_DIR/install-count"
    n=$(( $(cat "$count_file" 2>/dev/null || echo 0) + 1 ))
    echo "$n" > "$count_file"
    if (( n <= ${STUB_INSTALL_FAILURES:-0} )); then
        echo "E: Failed to fetch http://security.ubuntu.com/ubuntu/dists/noble/InRelease  Temporary failure resolving 'security.ubuntu.com'" >&2
        exit 100
    fi
fi
exit 0
STUB
    chmod +x "$dir/apt-get"

    cat > "$dir/sudo" <<'STUB'
#!/usr/bin/env bash
exec "$@"
STUB
    chmod +x "$dir/sudo"

    cat > "$dir/sleep" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$STUB_DIR/sleep-args"
STUB
    chmod +x "$dir/sleep"
}

apt_install_retries_on_transient_dns_failure() {
    local name=apt_install_retries_on_transient_dns_failure
    local bin="$WORK/retry-bin"
    make_stubs "$bin"
    if ! STUB_DIR="$bin" STUB_INSTALL_FAILURES=2 PATH="$bin:$PATH" \
        bash "$APT_INSTALL" libclang-dev > "$bin/out" 2>&1; then
        fail "$name" "helper exited non-zero: $(tail -3 "$bin/out")"
        return
    fi
    local runs sleeps
    runs=$(cat "$bin/install-count" 2>/dev/null || echo 0)
    sleeps=$(tr '\n' ' ' < "$bin/sleep-args" 2>/dev/null || true)
    if [[ "$runs" != 3 ]]; then
        fail "$name" "expected apt-get install to run 3 times, got $runs"
        return
    fi
    if [[ "$sleeps" != "5 15 " ]]; then
        fail "$name" "expected backoff sleeps '5 15', got '$sleeps'"
        return
    fi
    pass "$name"
}

apt_install_fails_after_three_attempts() {
    local name=apt_install_fails_after_three_attempts
    local bin="$WORK/fail-bin"
    make_stubs "$bin"
    local rc=0
    STUB_DIR="$bin" STUB_INSTALL_FAILURES=99 PATH="$bin:$PATH" \
        bash "$APT_INSTALL" libclang-dev > "$bin/out" 2>&1 || rc=$?
    if [[ "$rc" -eq 0 ]]; then
        fail "$name" "helper exited 0 with an always-failing apt-get"
        return
    fi
    if ! grep -q '3 attempts' "$bin/out"; then
        fail "$name" "output does not name the attempt count: $(tail -3 "$bin/out")"
        return
    fi
    local runs
    runs=$(cat "$bin/install-count" 2>/dev/null || echo 0)
    if [[ "$runs" != 3 ]]; then
        fail "$name" "expected apt-get install to run 3 times, got $runs"
        return
    fi
    pass "$name"
}

no_workflow_calls_apt_get_directly() {
    local name=no_workflow_calls_apt_get_directly
    local hits
    hits=$(grep -rn 'apt-get install' "$REPO_ROOT/.github/workflows/" || true)
    if [[ -z "$hits" ]]; then
        pass "$name"
    else
        fail "$name" "direct apt-get install remains: $hits"
    fi
}

apt_install_retries_on_transient_dns_failure
apt_install_fails_after_three_attempts
no_workflow_calls_apt_get_directly

if ((failures > 0)); then
    echo "apt-install-test: $failures case(s) failed" >&2
    exit 1
fi
echo "apt-install-test: all cases passed"
