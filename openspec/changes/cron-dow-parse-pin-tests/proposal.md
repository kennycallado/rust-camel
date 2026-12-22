# Proposal: cron-dow-parse-pin-tests

## Why

The holistic review of `cron-unix-dow` (bd rc-fhixe) flagged a coverage gap in
`parse_dow_endpoint` (crates/components/camel-cron/src/lib.rs:222): only the
ambiguous branch (`1-FRI` → "numeric and named endpoints cannot be mixed") is
pinned by a test. The plain invalid-value branch — a token that passes the
digit gate (≥1 ASCII digit, lib.rs:189) but whose endpoint, after `/` and `-`
splitting, fails `u32` parse with no alphabetic byte (negative `-1`, empty
endpoint `1-`) → "expected a number 0-7" — is reachable at end-to-end schedule
parse but has no pin test. Digit-less tokens (empty list token, `#`) take the
PassThrough exit and surface only via the crate-parse wrapper. A future
refactor could silently change or drop that rejection message. Canon
(`openspec/specs/cron-schedule-semantics`) pins the 8 / mixed / descending /
zero-step rejections but not the plain branch.

## What Changes

Tests only, single crate `camel-component-cron`, inline `mod tests` in
`src/lib.rs`:

- Add `test_rejects_negative_dow_endpoint`: schedule dow `-1` must fail with
  the plain-branch message (probed: `invalid day-of-week value in '-1':
  expected a number 0-7`); assert class (`day-of-week`) + exact branch text
  (`expected a number 0-7`), matching the existing pin-test style.
- Add `test_rejects_empty_dow_list_token`: schedule dow `1,,2` must fail via
  the crate-parse wrapper (probed: `invalid cron expression '0 2 * * 1,,2': …`);
  assert our stable wrapper prefix `invalid cron expression`, not the cron
  crate's own message.

Excluded: production code changes (unless a pin test exposes a real defect —
then STOP and park for the human), `docs/**`, spec deltas (`skip_specs: true`
— behavior already conforms to the existing "Out-of-range and ambiguous
day-of-week tokens are rejected" requirement), other crates. Also excluded:
the sibling step-parse branch (`1/x` → "invalid day-of-week step in '1/x':
step must be a positive integer", lib.rs:173-177) — reachable and unpinned,
but outside bd rc-fhixe's named scope; filed as a separate bd follow-up.

## Acceptance criteria

- Both new tests exist, fail-first against no code change is N/A (tests only
  assert existing behavior — they must pass immediately after authoring;
  their "pin" value is guarding the branch against future change).
- `cargo test -p camel-component-cron`: 48 → 50 passing, 0 failing.
- `openspec validate cron-dow-parse-pin-tests --type change --json` passes
  with `skip_specs: true`.

## Risk budget

Zero-risk: no production code, no public API change, no docs. The only risk
is assertion brittleness — mitigated by substring/class assertions matching
the crate's existing style, never full-Display equality.

Bd: rc-fhixe
