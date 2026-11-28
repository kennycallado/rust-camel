# Design: lint-deprecated-walk

## Approach

One edit point: `lint_no_deprecated` (`scripts/xtask/src/lint_no_deprecated.rs:415-424`) builds its `roots` vec from `crates/` + `bridges/`-when-present. The change widens that list to six roots — `crates/`, `bridges/` (when present), `scripts/`, `examples/`, `benchmarks/`, `fuzz/` — and turns missing roots into skips: each root is pushed only when `.is_dir()`, so a missing directory is not an error. Everything downstream (per-file `scan_src`, `marked` aggregation, ratchet equality in `check_ratchet`, exclusion pruning via `is_excluded_dir`) already treats roots uniformly and needs no change. `target/`, `.worktrees/`, `node_modules/`, `archive/` stay pruned at the `WalkDir` level; `.git` never matches because the six roots are fixed workspace-relative paths and `.git` sits at the workspace root, outside all of them.

TDD order per the mission:

1. **Reproduce first**: `walk_covers_scripts_examples_benchmarks_and_fuzz` seeds a synthetic root with an *unmarked* suppression under `examples/` and asserts it is flagged — the test is red on the current walk and green once the walk widens.
2. Add the six prescribed tests (names fixed by the mission), then widen the walk until green.
3. Replace `walk_error_is_error_not_ok` (which asserts a missing `crates/` fails the walk) with the prescribed `missing_root_directory_is_not_an_error` — the old behavior contradicts the new requirement. Real walk I/O errors on existing roots keep the `cannot walk` hard-error path.

**The trap**: the lint's own source and tests live under `scripts/` and are full of `#[allow(deprecated)]`-shaped *string literals* and doc prose. `scan_src` parses with `syn` and visits AST attribute paths only; literals and comments never become attributes, so they cannot self-flag. Guard test `lint_own_test_fixtures_do_not_self_flag` scans the lint's own file via `include_str!` and asserts zero violations; if it ever flags, the scanner is wrong — fix the scanner, never add markers to fixtures.

**Resolution policy** (whatever the widened walk finds): probes on the dispatch tree (`main` @ `f42cfbd9d`, 2026-11-28) found zero real suppression or declaration attributes under `scripts/`, `examples/`, `benchmarks/`, `fuzz/` — every grep hit is a fixture literal or doc line. Expected ratchet delta is therefore 0 (value stays 4); if the widened lint run disproves a probe, the finding is resolved per ADR-0090 (delete, or mark + raise the ratchet with the reason in its header) before the plan bless, and the delta is revisited. A declared `#[deprecated]` outside `crates/` is fixed, never suppressed.

## Affected crates

- `xtask` (scripts/xtask): walk roots in `lint_no_deprecated.rs`, its test module, and `ratchet-allow-deprecated.max` (header scope line always; value + inventory only if the widened walk finds real findings). No other file.

## Architecture boundaries

Tooling-lane change only; the kernel (Runtime/DSL/Components) is untouched. Hexagonal boundaries are not crossed: `xtask` reads the tree, no product crate changes. ADR-0090 (delete, do not hide) governs every new marker decision; ADR-0091 style norms apply to the new code.

## Phases

Single phase. Tasks: (1) reproduce-first test + six prescribed tests; (2) widen the walk, missing-root skip, retire the obsolete walk-error test; (3) real-tree run + unconditional ratchet header/value reconciliation (the header's scope line "under crates/ and bridges/" is wrong after the change even at delta 0 — it is rewritten to the six roots; the doc comment on `lint_no_deprecated` is updated with it), the run doubling as proof that every `.rs` file in the new roots parses (a `Cannot parse` error is fixed at its source or reported back before the plan bless, never absorbed by an excluded directory without a recorded reason); (4) spec delta + docs alignment. All four land in one review pass before the gate sweep.

## Design decisions

- **Skip, not error, for missing roots**: the mission mandates it ("Missing directories are not an error"); `crates/` is de-facto always present, so the skip cannot mask a broken checkout — a workspace without `crates/` still ratchet-checks (a missing ratchet file stays a hard error).
- **Self-flag guard via `include_str!`**: scanning the lint's own file is the exact mission trap made executable, and it stays meaningful as the file grows (any real suppression added to the lint's source must carry a marker like anywhere else).
- **No `--ignored`/feature gates**: the lint is a unit-testable pure function over a directory tree; all six prescribed tests are ordinary `#[test]`s with `tempfile` roots, following the existing test-module patterns (`seed_ratchet`, `seed_source`, `marked_suppressions`).
