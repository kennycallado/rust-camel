# Proposal: camel-test-failure-expect-extract

## Why

`crates/camel-cli/src/commands/test/runner.rs` crossed the 1k-line threshold
(1090 lines) after the `expectFailure` feature (bd rc-pqnys, follow-up of
mission 743). The `test/` directory already has an established decomposition
pattern: `document.rs` (1131 lines) hosts `#[path = "..."] mod ...;` sibling
modules (`document_error.rs`, `document_interpolate.rs`, `document_parse.rs`)
and wires their items back with `use`/`pub use`. Extracting the
failure-expectation block into a sibling module trims `runner.rs` by ~51
lines (1090 → ≈ 1039) and separates the `expectFailure` concern without
changing behaviour.

## What Changes

- New sibling module `crates/camel-cli/src/commands/test/expect_failure.rs`,
  declared from `runner.rs` with the same `#[path = "expect_failure.rs"]
  mod expect_failure;` pattern.
- Pure move of the two `expectFailure`-exclusive items: `is_harness_fault`
  and `evaluate_failure_expectation` (docs/comments byte-identical).
- Minimal import ripple in `runner.rs`: drop `ExpectFailureDoc` from its
  `use super::document::{...}` list, add the mod wiring plus one private
  `use expect_failure::{...}` so every call site (in `run_phases` and in
  `runner_tests.rs` via `use super::*`) stays byte-identical.
- Explicitly NOT moved: `DeliveryError` (shared by the non-`expectFailure`
  delivery path), the inline "<failure> delivery succeeded" row in
  `run_phases`, and `runner_tests.rs` (stays wired from `runner.rs`).

## Spec impact

Pure refactor, zero behaviour change: no error strings, row formats, test
semantics, or `document.rs` siblings touched. `skip_specs: true` — no
requirement, scenario, or capability surface changes (see design.md
"Spec impact").

## Acceptance criteria

- `runner.rs` reduced from 1090 to ≈ 1039 lines by the extraction (not
  sub-1k — further extractions are out of scope); new module ≈ 70 lines,
  under every size/lint threshold, and compiles.
- All `commands::test` suites (expect_failure, document_tests, driver_tests,
  scenario_tests, runner_tests) pass; the 26 pre-existing `commands::job`
  environmental failures ("camel binary not built") are recorded as
  pre-existing, unrelated.
- Zero diff in behaviour: error strings, row labels (`<failure>`, `<settle>`),
  and verdict classes unchanged.
- Gates: `cargo test -p camel-cli --lib`, `cargo clippy -p camel-cli
  -- -D warnings` and `cargo clippy -p camel-cli --no-default-features
  --features flavor-regular,exec --all-targets -- -D warnings` (the two
  AGENTS.md registry rows), `cargo fmt --check --all`,
  `cargo xtask lint-unwrap`, `bash scripts/gates-local.sh`,
  `openspec validate`.

## Risk budget

Low: a pure move between sibling modules of the same crate. Acceptable risk:
visibility widening (`pub(super)`) on the two moved functions; no public API
change. Out of bounds: any logic, error-string, or test-semantics change; any
edit to `document.rs` siblings, `.github/`, ADRs, `.opencode/`.

Bd: rc-pqnys
