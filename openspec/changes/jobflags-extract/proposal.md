# Proposal: jobflags-extract

## Why

`crates/camel-cli/src/commands/job/mod.rs` grew to 2163 lines. It mixes the
job CLI surface (`JobArgs`, `run_job`, report/execution wiring) with a
self-contained dynamic-flag engine: three tail pre-scans
(`tail_config_override`, `tail_has_help`, `tail_terminator_boundary`) and the
phase-2 lowering engine (`LoweredDynamic`, `DynamicFlagError`, its `Display`
impl, `lower_dynamic_flags`). The engine is cohesive, has exactly one
external caller (`run_job`) plus two test modules (`flags_tests.rs`,
`tests.rs`), and
touches nothing else in the crate — a textbook module extract. Forwarded
finding from an r_glm task review (bd rc-gne15, p3).

## What Changes

- New `crates/camel-cli/src/commands/job/flags.rs` hosting the six moved
  items (tail pre-scans + lowering engine), byte-identical bodies, `pub(super)`
  visibility where the parent consumes them.
- `mod.rs` loses the moved blocks and gains two declarations, `mod flags;`
  plus a private `use flags::{...}` import; `run_job` call sites stay
  byte-identical.
- `flags_tests.rs` stays byte-identical (`#[cfg(test)] mod flags_tests;`
  remains declared in `mod.rs`, so `super::` still resolves to `job`).
- `tests.rs` stays byte-identical: it imports the pre-scans from `super`
  (tests.rs :603 `use super::{tail_config_override, tail_has_help};`,
  tests at :753–771), served by the same private re-import.
- `flags_tests.rs` :277–280 additionally reads all three `LoweredDynamic`
  fields through the inferred return type — covered by the same wiring.

Explicitly excluded: any behavior change, renames, signature changes beyond
visibility, doc edits, spec deltas (`skip_specs: true` — no canon spec
describes camel-cli internal module layout).

## Acceptance criteria

- All six engine items live in `commands/job/flags.rs`; `mod.rs` carries
  `mod flags;` and the private re-import, nothing else changes.
- Diff is relocation + visibility only; each moved block is verified
  against its exact baseline range (extraction diff, not `git diff`,
  which omits the untracked flags.rs) allowing only the prescribed
  `pub(super)` tokens inside the blocks and the two added `mod.rs`
  declarations; evidence returned in the implementing task's report and
  recorded in the bd issue and the park report (never appended to the
  blessed change-dir artifacts — the apply-gate hash must stay valid).
- `cargo test -p camel-cli --lib commands::job` green with the same test
  inventory as before the move (no tests added, removed, or edited).
- camel-cli lane row green: `cargo test -p camel-cli --no-default-features
  --features flavor-regular,exec --no-fail-fast`.
- `cargo fmt --check --all`, `cargo clippy -p camel-cli --all-targets
  -- -D warnings`, `bash scripts/gates-local.sh` (exit 0),
  `openspec validate jobflags-extract --type change --json` clean.

## Risk budget

Minimal: single crate, no cross-crate surface, no behavior change. The only
meaningful risks are (a) accidental token drift in the moved block —
mitigated by the byte-identical audit — and (b) visibility wider than
necessary — mitigated by `pub(super)` as the maximum granted anywhere.

Refs: bd rc-gne15. Affects camel-cli only; no Runtime/DSL/Components/
Services/Languages/Functions boundary is touched (CLI module layout).
