# Proposal: lint-deprecated-walk

## Why

Mission 625 gave `cargo xtask lint-no-deprecated` an inline `// allow-deprecated: <reason>` marker with an exact-count ratchet, but the directory walk only covers `crates/` (always) and `bridges/` (when present) — `scripts/xtask/src/lint_no_deprecated.rs:412-424`. The ADR-0090 guarantee therefore stops at the crate boundary: `scripts/` (30 `.rs` files), `examples/` (120), `benchmarks/` (30) and `fuzz/` (10) are unscanned. A suppression or a declared `#[deprecated]` outside `crates/` passes the lint today. Design-time probes (2026-11-28) found no real attributes in those roots — every grep hit in `scripts/` is a string literal or doc line inside the lint's own fixtures — so the widened walk is expected to land with ratchet delta 0, but the guarantee (not the current count) is the deliverable.

Follow-on to mission 625 (bd `rc-efo1d`); this mission is bd `rc-2y2fz`.

## What Changes

- The walk builds one root list: `crates/`, `bridges/` (when present), `scripts/`, `examples/`, `benchmarks/`, `fuzz/`. A missing root directory is skipped, not an error; build output (`target/`) and VCS/bookkeeping directories stay excluded.
- Whatever the widened walk finds is resolved properly per ADR-0090: delete a suppression whose call can use the current API, or mark it with `// allow-deprecated: <reason>` and raise `scripts/xtask/ratchet-allow-deprecated.max` with the reason recorded in its header. A declared `#[deprecated]` outside `crates/` is a violation to fix, not to suppress.
- A prescribed regression test reproduces today's gap first (a suppression under `examples/` goes unflagged).
- A trap guard: the lint's own source and tests under `scripts/` are full of `#[allow(deprecated)]`-shaped string literals and doc prose; the scanner matches AST attribute paths only, so they must not self-flag. If the widened walk flags them, the scanner is wrong — fix the scanner, never add markers to the lint's fixtures.
- Spec delta: MODIFIED requirement on the scanned roots of `allow-deprecated-ratchet`; every existing scenario preserved verbatim; six new scenarios (five under the marker requirement, one under the ratchet requirement), the canonical one stating the six roots and the ratchet-equals-total rule.

Affected: `scripts/xtask` only (lint + ratchet file + tests). No new dependency. No product crate touched.

## Acceptance criteria

- `cargo xtask lint-no-deprecated` walks the six roots; a suppression and a declaration seeded under `examples/` or `scripts/` are flagged.
- Missing root directories (e.g. `bridges/`) do not error.
- The lint's own source, scanned as a fixture, reports zero violations (no self-flag).
- The ratchet value equals the total marked count across all six roots (expected: still 4).
- All six prescribed tests exist and pass; `bash scripts/gates-local.sh` green.

## Risk budget

Low: one tooling crate, no runtime code. Risk is confined to the trap (fixture literals self-flagging) and to the ratchet bookkeeping; both carry dedicated tests. Out of bounds: changing marker semantics, the ratchet file format, or any crate under `crates/`.
