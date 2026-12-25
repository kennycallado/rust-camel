#!/usr/bin/env bash
# shellcheck shell=bash
#
# verify-static-linking-test.sh — offline battery for
# scripts/verify-static-linking.sh (bd rc-kbu4x.5).
#
# Builds real ELF fixtures with the host C compiler: a dynamically linked
# executable (interpreter + NEEDED), a shared library (NEEDED, no
# interpreter), and a static executable (neither). Also covers the
# fail-closed cases: missing file, non-ELF input, and readelf unavailable.
#
# Usage: bash scripts/tests/verify-static-linking-test.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VERIFY_SCRIPT="$REPO_ROOT/scripts/verify-static-linking.sh"

ROOT="$(mktemp -d)"
trap 'rm -rf "$ROOT"' EXIT

CC_BIN="${CC:-cc}"
if ! command -v "$CC_BIN" >/dev/null 2>&1; then
  echo "FAIL: C compiler '$CC_BIN' not found on PATH" >&2
  exit 1
fi

DYN="$ROOT/dyn"
STATIC="$ROOT/static"
SHARED="$ROOT/libneeded.so"
NONELF="$ROOT/not-an-elf"
MISSING="$ROOT/does-not-exist"

printf 'int main(void){return 0;}\n' >"$ROOT/main.c"
"$CC_BIN" "$ROOT/main.c" -o "$DYN"

printf 'void _start(void){}\n' >"$ROOT/start.c"
"$CC_BIN" -nostdlib -static -Wl,-e,_start "$ROOT/start.c" -o "$STATIC"

printf 'void f(void){extern int puts(const char*); puts("x");}\n' >"$ROOT/lib.c"
"$CC_BIN" -shared -fPIC "$ROOT/lib.c" -o "$SHARED"

printf 'not an ELF file\n' >"$NONELF"

PASSED=0
FAILED=0

pass() {
  PASSED=$((PASSED + 1))
  printf 'ok - %s\n' "$1"
}

fail() {
  FAILED=$((FAILED + 1))
  printf 'FAIL - %s\n' "$1" >&2
  if [[ -n "${2:-}" ]]; then
    printf '%s\n' "$2" >&2
  fi
}

run_verify() {
  RC=0
  OUT="$("$VERIFY_SCRIPT" "$@" 2>&1)" || RC=$?
}

# 1. Dynamically linked executable: must fail with interpreter + NEEDED evidence.
run_verify "$DYN"
if [[ "$RC" -ne 0 && "$OUT" == *"$DYN"* &&
  "$OUT" == *"Requesting program interpreter"* && "$OUT" == *"(NEEDED)"* ]]; then
  pass "dynamic executable rejected with named interpreter and NEEDED evidence"
else
  fail "dynamic executable must fail naming binary + interpreter + NEEDED (rc=$RC)" "$OUT"
fi

# 2. Shared library: NEEDED without an interpreter still fails (check b alone).
run_verify "$SHARED"
if [[ "$RC" -ne 0 && "$OUT" == *"$SHARED"* && "$OUT" == *"(NEEDED)"* ]]; then
  pass "shared library rejected on NEEDED evidence alone"
else
  fail "shared library must fail naming binary + NEEDED (rc=$RC)" "$OUT"
fi

# 3. Statically linked executable: must pass.
run_verify "$STATIC"
if [[ "$RC" -eq 0 ]]; then
  pass "static executable accepted"
else
  fail "static executable must pass (rc=$RC)" "$OUT"
fi

# 4. Mixed arguments: one failing binary fails the whole invocation and names it.
run_verify "$STATIC" "$DYN"
if [[ "$RC" -ne 0 && "$OUT" == *"$DYN"* ]]; then
  pass "mixed invocation fails and names the dynamic binary"
else
  fail "mixed invocation must fail naming the dynamic binary (rc=$RC)" "$OUT"
fi

# 5. Missing file: fail closed, naming the path.
run_verify "$MISSING"
if [[ "$RC" -ne 0 && "$OUT" == *"$MISSING"* ]]; then
  pass "missing file rejected"
else
  fail "missing file must fail naming the path (rc=$RC)" "$OUT"
fi

# 6. Non-ELF file: must not pass vacuously.
run_verify "$NONELF"
if [[ "$RC" -ne 0 && "$OUT" == *"$NONELF"* ]]; then
  pass "non-ELF file rejected"
else
  fail "non-ELF file must fail naming the path (rc=$RC)" "$OUT"
fi

# 7. readelf absent: must fail closed even for a valid static binary.
EMPTY_DIR="$ROOT/empty-path"
mkdir -p "$EMPTY_DIR"
BASH_BIN="$(command -v bash)"
RC=0
OUT="$(PATH="$EMPTY_DIR" "$BASH_BIN" "$VERIFY_SCRIPT" "$STATIC" 2>&1)" || RC=$?
if [[ "$RC" -ne 0 && "$OUT" == *"readelf"* ]]; then
  pass "missing readelf rejected before inspecting the binary"
else
  fail "missing readelf must fail naming readelf (rc=$RC)" "$OUT"
fi

# 8. No arguments: usage error.
run_verify
if [[ "$RC" -ne 0 && "$OUT" == *"Usage:"* ]]; then
  pass "no-argument invocation rejected with usage"
else
  fail "no-argument invocation must fail with usage (rc=$RC)" "$OUT"
fi

printf 'passed: %d, failed: %d\n' "$PASSED" "$FAILED"
[[ "$FAILED" -eq 0 ]]
