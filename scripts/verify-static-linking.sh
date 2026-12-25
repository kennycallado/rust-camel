#!/usr/bin/env bash
# shellcheck shell=bash
#
# verify-static-linking.sh — fail unless every argument is a statically linked
# ELF binary (bd rc-kbu4x.5).
#
# The release matrix ships slim and regular MUSL binaries as static artifacts.
# A dynamic-linking requirement added by a dependency would keep the build
# green while breaking that distribution model, so the check is explicit:
#   a) no program interpreter: `readelf -l` has no "Requesting program
#      interpreter" line;
#   b) no dynamic dependencies: `readelf -d` has no "(NEEDED)" lines.
# A fully static non-PIE has no dynamic section; a static-PIE has one without
# NEEDED entries — both yield zero. GNU readelf reads foreign ELF (aarch64 on
# an x86_64 host), so the check needs no emulation.
#
# Fail-closed: missing file, unreadable/non-ELF input, and absent readelf all
# exit non-zero rather than passing vacuously.
#
# Usage: scripts/verify-static-linking.sh <binary>...

set -euo pipefail

if [[ $# -eq 0 ]]; then
  printf 'Usage: %s <binary>...\n' "$(basename "$0")" >&2
  exit 2
fi

if ! command -v readelf >/dev/null 2>&1; then
  printf 'ERROR: readelf not found on PATH; cannot verify static linking\n' >&2
  exit 2
fi

status=0
for bin in "$@"; do
  if [[ ! -e "$bin" ]]; then
    printf 'FAIL: %s: file does not exist\n' "$bin" >&2
    status=1
    continue
  fi
  if [[ ! -f "$bin" ]]; then
    printf 'FAIL: %s: not a regular file\n' "$bin" >&2
    status=1
    continue
  fi

  if ! headers="$(readelf -l "$bin" 2>&1)"; then
    printf 'FAIL: %s: not a readable ELF binary: %s\n' "$bin" "$headers" >&2
    status=1
    continue
  fi

  interpreter="$(printf '%s\n' "$headers" | grep -F 'Requesting program interpreter' || true)"
  if [[ -n "$interpreter" ]]; then
    printf 'FAIL: %s: dynamically linked ELF requests a program interpreter:\n  %s\n' \
      "$bin" "$interpreter" >&2
    status=1
  fi

  needed="$(readelf -d "$bin" 2>/dev/null | grep -F '(NEEDED)' || true)"
  if [[ -n "$needed" ]]; then
    printf 'FAIL: %s: dynamic dependencies present:\n%s\n' "$bin" "$needed" >&2
    status=1
  fi

  if [[ -z "$interpreter" && -z "$needed" ]]; then
    printf 'OK: %s: statically linked (no program interpreter, no NEEDED entries)\n' "$bin"
  fi
done

exit "$status"
