# Proposal: musl-fetch-backoff-budget

## Why

`fetch_musl_toolchain` in `bridges/{jms,cxf,xml}/build-native.sh` computes
`elapsed`/`remaining` at the top of the retry loop, then after a failed
`curl` attempt caps the backoff sleep with the STALE pre-attempt
`remaining`:

```sh
if (( delay > remaining )); then delay=$remaining; fi
sleep "$delay"
```

A slow failing attempt (one that consumes the residual budget — the exact
case `--max-time "${remaining}"` allows) still sleeps up to the old
remainder, so wall clock can reach up to one backoff period past the
budget (default schedule caps at 60 s: 600 s -> ~660 s); the 2x
structural bound (sleep <= stale remainder == full budget) is reachable
only through a `MUSL_FETCH_DELAYS` override with delays on the order of
the budget, which only the offline battery sets. Found by the 2026-11-08 retro-audit,
verified against the script (bd **rc-isyr4**, p3). It does not fail open
and does not weaken the SHA pin; the consequence is a slower CI failure —
but the budget header promises a bounded fetch and CI time is the cost.

## What Changes

- The three bridge scripts carry a byte-identical `fetch_musl_toolchain`
  (verified: extracted function md5 `076938dc` matches in jms/cxf/xml).
  Apply the same fix to all three: after a failed attempt re-compute
  `elapsed`/`remaining` from `SECONDS`; give up immediately on
  `remaining <= 0` (same error path, no sleep); otherwise cap the backoff
  delay at the fresh remainder before sleeping. Top-of-loop check stays.
- Extend the offline stub battery `scripts/tests/musl-fetch-retry-test.sh`
  (CI-wired at `.github/workflows/ci.yml:461`) with a slow-failing-attempt
  scenario that pins the budget: stub server sleeps per request before
  answering 504; the harness logs every `sleep` argument plus the wall
  position and asserts the scheduled wake-up never crosses
  `budget + 1s` (integer-`SECONDS` truncation slack).
- Header comment in each script documents the fresh-remainder cap.
- Excluded: no Rust crates, no Java logic, no SHA-pin or verify-path
  changes, no docs/**.

`skip_specs: true` — CI shell-script hardening, no product behavior, no
requirements-bearing spec delta.

## Acceptance criteria

- Battery reproduces the overshoot before the fix (wake-up 6s > budget 4s
  + 1s slack in the slow-attempt scenario) and passes after.
- All battery tests green post-fix (existing 7 + new scenario).
- `bash -n` clean on all three edited scripts.
- Retry count and SHA verification paths unchanged (request-count and
  parity tests still pass).
- Diff contains zero `*.rs` / `Cargo.toml` files.

## Risk budget

Low: ~6-line shell edit repeated in three byte-identical functions, one
battery scenario. Out of bounds: changing backoff schedule values, the
SHA pin, curl flags, or the give-up error message contract beyond the
existing text.

Bd: rc-isyr4
