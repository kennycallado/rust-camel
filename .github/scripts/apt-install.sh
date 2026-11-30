#!/usr/bin/env bash
# apt-get install with bounded retries.
#
# GitHub-hosted runners occasionally hit a DNS blip on security.ubuntu.com
# (`Temporary failure resolving 'security.ubuntu.com'`); a bare apt-get then
# kills the job before cargo ever runs. Runs `apt-get update` and
# `apt-get install -y --no-install-recommends` as one unit: up to 3 attempts
# with 5 s / 15 s backoff. sudo is used only when the caller is not root.
#
# Usage: .github/scripts/apt-install.sh <package>...
# Exit status: 0 when the install succeeds, 1 after 3 failed attempts,
#              2 on bad usage. On failure the last apt output and the
#              attempt count are printed.
set -euo pipefail

ATTEMPTS=3
DELAYS=(5 15)

if [[ $# -eq 0 ]]; then
    echo "usage: $0 <package>..." >&2
    exit 2
fi

apt() {
    if [[ "$(id -u)" -eq 0 ]]; then
        apt-get "$@"
    else
        sudo apt-get "$@"
    fi
}

last_output=""
for ((attempt = 1; attempt <= ATTEMPTS; attempt++)); do
    if last_output=$(apt update 2>&1 && apt install -y --no-install-recommends "$@" 2>&1); then
        exit 0
    fi
    if ((attempt < ATTEMPTS)); then
        echo "apt-install: attempt ${attempt}/${ATTEMPTS} failed; retrying in ${DELAYS[attempt - 1]}s" >&2
        sleep "${DELAYS[attempt - 1]}"
    fi
done

printf '%s\n' "$last_output" >&2
echo "apt-install: apt-get failed after ${ATTEMPTS} attempts" >&2
exit 1
