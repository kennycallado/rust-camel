# Design: cron-dow-parse-pin-tests

## Approach

Add two pin tests to the inline `mod tests` of
`crates/components/camel-cron/src/lib.rs`, exercising the existing rejection
paths end-to-end through `CronConfig::from_uri` (the same entry the existing
pin tests use). No production code changes.

## Probe + audit (mission 812, recorded pre-bless)

Static + empirical probe of `camel-component-cron` (dir
`crates/components/camel-cron`), done once in STAGE 1; conclusions below are
authoritative for the tests' assertions.

### Branch map of `parse_dow_endpoint` (src/lib.rs:222-243)

Call chain: `CronConfig::from_uri` → `from_components` → `validate` (lib.rs:103)
→ `normalized_cron_expression` (lib.rs:86, 5-field check → `translate_unix_dow(fields[4])`)
→ `translate_unix_dow` (lib.rs:143, splits on `,`, per-token `translate_dow_token`)
→ `parse_dow_endpoint` per range endpoint.

Three error branches, all `CamelError::EndpointCreationFailed`:

1. **Ambiguous branch** (token mixes digits and letters): `ambiguous
   day-of-week value '{part}': numeric and named endpoints cannot be mixed`.
   PINNED by `test_rejects_mixed_dow_endpoints` (`1-FRI`, lib.rs:636).
2. **Plain branch**: token that passes the digit gate at lib.rs:189 (≥1
   ASCII digit, so NOT PassThrough) but whose endpoint, after `/` and `-`
   splitting, fails `u32` parse and contains no ASCII alphabetic byte — e.g.
   `-1` (split_once('-') → empty start), `1-` (empty end). Message:
   `invalid day-of-week value in '{part}': expected a number 0-7`. NOT
   pinned — target of `test_rejects_negative_dow_endpoint`. Digit-less
   tokens (empty list token as in `1,,2`, `#`) take the PassThrough exit
   instead and surface only via the crate-parse wrapper (branch 4 below).
3. **Out-of-range branch** (parsed value > 7): `invalid day-of-week value in
   '{part}': expected 0-7 (Unix day-of-week)`. PINNED by `test_rejects_dow_8`
   (lib.rs:610).
4. **Step-parse branch** (sibling, lib.rs:173-177): `invalid day-of-week
   step in '{part}': step must be a positive integer` (`1/x`) and the
   zero-step form (lib.rs:178-182, pinned by `test_rejects_zero_dow_step`).
   The `1/x` form is reachable and unpinned — OUT of this change's bd scope;
   filed as a bd follow-up (discovered-from rc-fhixe).

Routing detail for `-1` (statically traced): token `-1` contains an ASCII
digit so it does NOT take the PassThrough exit (lib.rs:189); it contains `-`
so `split_once('-')` yields `("", "1")`; `parse_dow_endpoint("", "-1")` fails
`u32` parse on the empty start with no alphabetic bytes → plain branch with
`part = "-1"`.

### Empirical probe (run in worktree, scratch test since deleted)

- `CronConfig::from_uri("cron:test?schedule=0%202%20*%20*%20-1")` →
  `Endpoint creation failed: invalid day-of-week value in '-1': expected a
  number 0-7`. Test-visible exactly as expected.
- `CronConfig::from_uri("cron:test?schedule=0%202%20*%20*%201,,2")` → the
  empty middle token takes the PassThrough exit (no digits, lib.rs:189), so
  the rejection surfaces one layer down: `normalized_cron_expression`
  reassembles `0 0 2 * * 2,,3`, the `cron::Schedule` parse in `validate`
  (lib.rs:125) fails, and our wrapper emits `Endpoint creation failed:
  invalid cron expression '0 2 * * 1,,2': 0 0 2 * * 2,,3`. The crate-parse
  rejection IS observable at end-to-end schedule parse → the optional
  `1,,2` test is in scope.

### Canon check

`openspec/specs/cron-schedule-semantics/spec.md`, requirement "Out-of-range
and ambiguous day-of-week tokens are rejected" (reject at endpoint creation
with an error naming the day-of-week field) has scenarios for 8 / mixed /
descending / zero-step. The plain branch already conforms to that
requirement's class (error naming day-of-week); `-1` is itself "a value
outside `0-7`" per the requirement text (spec.md:139) — only a scenario is
missing. `1,,2` is NOT one of the four enumerated forms (out-of-range /
descending range / mixed endpoints / zero step), so its wrapper error not
naming the day-of-week field is canon-neutral: not a defect, no STOP. No
canon wording conflicts with the probed messages. Tests-only change →
`skip_specs: true` with reason "tests only, behavior unchanged, existing
requirement covers the rejection class; plain-branch scenario deliberately
not added because behavior already exists".

### Assertion style (match existing pins)

Substring/class assertions with a custom failure message, never full-Display
equality (crates style, lib.rs:613, 639-640): `let msg = err.to_string();
assert!(msg.contains("day-of-week"), "unexpected error: {msg}");` plus the
branch-identifying substring.

## Affected crates

- camel-component-cron: +2 inline tests in `mod tests` (lib.rs). No `tests/`
  dir exists; none introduced. 48 → 50 tests. Lane note: AGENTS.md `##
  COMPONENT LANES` has no `camel-component-cron` row; the sweep prints
  `NO LANE` but does not block (no `tests/**`, no `[[test]]` target). The
  crate's own `cargo test -p camel-component-cron` is run as the lane
  equivalent per the mission order. Adding an AGENTS.md row is out of this
  change's single-crate scope.

## Architecture boundaries

Tests-only, inside the component crate. No Runtime / DSL / control-plane
surface touched; the pins guard existing component-level parse behavior that
already respects the endpoint-creation boundary (rejections surface at
endpoint creation, per canon).

## Alternatives considered

- Direct `translate_unix_dow("-1")` unit call: narrower, but the existing
  pins go through `from_uri` and the mission asks for end-to-end observable
  rejection; kept consistent.
- Asserting the cron crate's own message for `1,,2`: brittle (third-party
  wording); asserting our stable wrapper prefix `invalid cron expression`
  instead.
- Adding a plain-branch scenario to canon: rejected — behavior already
  exists and conforms; a spec delta would imply a behavior change.

Bd: rc-fhixe
