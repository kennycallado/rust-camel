# Tasks: lint-deprecated-walk

All work is in the `xtask` crate (`scripts/xtask`). Repo-relative paths. The test module lives at the bottom of `scripts/xtask/src/lint_no_deprecated.rs` (`#[cfg(test)] mod tests`, line 479). Existing helpers used by the new tests: `seed_ratchet(root, max)` and `seed_source(root, rel, src)` (both write into the tempdir passed as `root`), and `marked_suppressions(n)` (returns the three-line-per-suppression `String` source for `seed_source`). The lint entry point under test is `lint_no_deprecated(workspace_root: &Path) -> Result<Vec<Violation>, String>`; `RATCHET_FILE` is the ratchet file name constant.

## xtask lint walk

### Task 1.1: Reproduce-first test + six prescribed walk tests

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified — test module only)

**Steps:**
1. In `mod tests`, add the six prescribed tests below. Do not touch the implementation function yet. Pre-change expectations (record exactly this in the task report): walk-dependent tests are RED — `walk_covers_scripts_examples_benchmarks_and_fuzz` fails at assert 1 (`Ok([])` from the unscanned `examples/`; crates/ is seeded so there is no `cannot walk` noise), while `suppressed_deprecation_outside_crates_is_flagged`, `declared_deprecation_outside_crates_is_flagged`, and `ratchet_counts_suppressions_across_all_roots` fail via `Err` (missing-`crates/` `cannot walk` for the first two; stale-ratchet `Err` for the third, whose `crates/` seed walks clean but `fuzz/` is unscanned) — not via their own asserts; walk-independent tests are GREEN — `lint_own_test_fixtures_do_not_self_flag` and `missing_root_directory_is_not_an_error`. Net pre-change: 4 red, 2 green. All six flip green in task 1.2. Run `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated` and record the output.
2. Test specs (names are prescribed by the mission; keep them exactly):
   - `walk_covers_scripts_examples_benchmarks_and_fuzz`: setup — tempdir root with a clean `crates/x/src/lib.rs` (`seed_source(root, "crates/x/src/lib.rs", "pub fn seed() {}\n")`) and an unmarked suppression under `examples/`: `seed_source(root, "examples/a.rs", "#[allow(deprecated)]\npub fn a() {}\n")`, plus `seed_ratchet(root, 0)`. action 1 — `lint_no_deprecated(root.path())`. assert 1 — returns exactly 1 violation whose `file` contains `examples/`. This is the reproduce-first test: on the pre-change walk it returns `Ok([])` (examples/ unscanned; crates/ exists and is scanned, so no `cannot walk` noise) and assert 1 fails. action 2 — mark the examples site (prepend the marker line `// allow-deprecated: seeded site 0`) and seed one marked suppression (same three-line shape) in each remaining root: `crates/x/src/m.rs` (crates/ must hold a marked site too — its seeded `lib.rs` stays clean), `bridges/g/src/f.rs`, `scripts/b.rs`, `benchmarks/d.rs`, `fuzz/e.rs`; `seed_ratchet(root, 6)`; run the lint. assert 2 — `Ok(v)` with `v.is_empty()` (one marked suppression in each of the six roots, ratchet equals their total: the canonical walk-coverage scenario).
   - `suppressed_deprecation_outside_crates_is_flagged`: setup — tempdir, `seed_ratchet(root, 0)`, `seed_source(root, "scripts/tool.rs", "#[allow(deprecated)]\npub fn t() {}\n")`. action — run the lint. assert — exactly 1 violation, `file` contains `scripts/`, `line` == 1, snippet contains `// allow-deprecated: <reason>`.
   - `declared_deprecation_outside_crates_is_flagged`: setup — tempdir, `seed_ratchet(root, 0)`, `seed_source(root, "scripts/old.rs", "#[deprecated]\npub fn o() {}\n")` (mirrors the scenario's `scripts/` GIVEN). action — run the lint. assert — exactly 1 violation, `file` contains `scripts/`; the snippet does NOT contain `needs //` (a declaration carries no remedy).
   - `lint_own_test_fixtures_do_not_self_flag`: setup — none (compile-time embedding). action — `let src = include_str!("lint_no_deprecated.rs"); lint_no_deprecated_src(src, "scripts/xtask/src/lint_no_deprecated.rs")`. assert — `Ok(v)` with `v.is_empty()`; on failure the message must be reported (this is the trap guard: string-literal and doc-prose attribute shapes in this very file must not self-flag).
   - `ratchet_counts_suppressions_across_all_roots`: setup — tempdir, one marked suppression (marker line `// allow-deprecated: seeded site 0` + `#[allow(deprecated)]` + `pub fn s0() {}`) seeded at `crates/x/src/a.rs` and one at `fuzz/e.rs` (two roots, one marked suppression each), `seed_ratchet(root, 2)`. action — run the lint. assert — `Ok(v)` with `v.is_empty()` (count across roots equals 2). Then a second act — `seed_ratchet(root, 1)` and re-run: assert it returns `Err` containing `ratchet-allow-deprecated.max` and `suppressions: 2; ratchet value: 1`; that count is ABOVE the value, so the error does NOT contain `Stale ratchet` (`lint_no_deprecated.rs:167-172`). Then a third act — `seed_ratchet(root, 3)` and re-run: assert `Err` containing `suppressions: 2; ratchet value: 3` and `Stale ratchet` (`lint_no_deprecated.rs:173-176`: the across-all-roots count feeds the exact-count ratchet from the stale side).
   - `missing_root_directory_is_not_an_error`: setup — tempdir, `seed_ratchet(root, 0)`, one clean source `seed_source(root, "crates/x/src/a.rs", "pub fn a() {}\n")`; `bridges/` and `fuzz/` deliberately absent. action — run the lint. assert — `Ok(v)` with `v.is_empty()` (no `cannot walk` error).
3. Confirm the pre-change record matches the accounting in step 1: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated` — 4 red (`walk_covers…` at assert 1 with `Ok([])`; the other three via `cannot walk`/stale-ratchet `Err`), 2 green (the walk-independent pair), all pre-existing tests green. Record the output in the task report; the reproduce-first proof is the `walk_covers…` assert-1 failure.

**Tests:** (the six above ARE the tests; `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated`; `expected` pre-change: 4 red — `walk_covers…` at assert 1, the other three via `Err` — and 2 green)

**Acceptance:**
- The six test functions exist with exactly the prescribed names, in `mod tests` of `scripts/xtask/src/lint_no_deprecated.rs`.
- `cargo fmt --check -p xtask` exits 0; `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- Pre-change record matches step 1's accounting (4 red / 2 green; reproduce-first proof is the `walk_covers…` assert-1 failure, not a missing-root error).

- [x] 1.1

### Task 1.2: Widen the walk to the six roots; missing roots are skipped

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified — `lint_no_deprecated` fn + its doc comment; test module)

**Steps:**
1. In `lint_no_deprecated` (line ~415), replace the roots construction: define `const MEMBER_ROOTS: &[&str] = &["crates", "bridges", "scripts", "examples", "benchmarks", "fuzz"];` (documented const, matching the `MEMBER_ROOTS` precedent in `lint_test_sleep.rs:79`), and build the vec from it, pushing `workspace_root.join(name)` only when `.is_dir()`. `crates/` stays in the list like the others (a missing root is skipped per the new spec; the ratchet file check still hard-fails a broken tree). Keep the per-entry walk-error mapping (`cannot walk …`) for real I/O errors on existing roots.
2. Update the doc comment (lines 412-414) to name all six roots, the skip rule ("a root directory that does not exist is skipped and is not an error"), and keep the exclusion note (`target/`, `.worktrees/`, `node_modules/`, `archive/` stay pruned via `is_excluded_dir`).
3. Replace `walk_error_is_error_not_ok` (test module, line ~707) with `missing_root_directory_is_not_an_error` semantics already added in task 1.1: delete the obsolete test (it asserts missing `crates/` → error, which contradicts the blessed spec; no canonical scenario covered it).
4. Run the full test module: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated` — all tests green, including the six new ones and every pre-existing one (`walk_error_is_error_not_ok` is gone; nothing else referenced it).

**Tests:**
- all six tests from task 1.1: `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated`; `expected`: all green (the reproduce-first test flips green here)

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated` exits 0.
- `cargo fmt --check -p xtask` and `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- The doc comment names the six roots and the skip rule.

- [x] 1.2

### Task 1.3: Real-tree run + ratchet header reconciliation

**Files:**
- `scripts/xtask/ratchet-allow-deprecated.max` (modified — header scope line; value + inventory only if the widened walk finds real findings)

**Steps:**
1. Run the widened lint on the real worktree tree: `cargo run -p xtask --no-default-features -- lint-no-deprecated` from the worktree root (`CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target`). Record (a) finding count and (b) the marked count the ratchet check reports, in the task report.
2. If the run reports violations (suppressions or declarations in the new roots — probes predict zero): resolve per ADR-0090 before anything else — delete the suppression where the current API works, or add `// allow-deprecated: <reason>` and raise the ratchet value + record the reason in the header inventory; a declared `#[deprecated]` outside `crates/` is fixed (removed), never suppressed. Re-run until clean. If a `Cannot parse` error appears for a new-root `.rs` file, STOP and report it back (do not exclude the file).
3. Rewrite the header scope line of `scripts/xtask/ratchet-allow-deprecated.max`: replace `the number of marked suppressions under crates/ and bridges/` (the phrase spans lines 14-15) with `the number of marked suppressions under crates/, bridges/, scripts/, examples/, benchmarks/, and fuzz/`; re-wrap at 80 columns, keep the `#` prefixes and the single data line. Update the doc comment reference in `lint_no_deprecated.rs` if it mentions the ratchet scope. The integer data line stays `4` unless step 2 found real findings (probes predict it stays 4).
4. Re-run the lint: exit 0, findings 0, ratchet equal. Record final ratchet value (expected 4).

**Tests:**
- `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask --no-default-features lint_no_deprecated`; `expected`: green (ratchet tests still pass with value 4)
- `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo run -p xtask --no-default-features -- lint-no-deprecated`; `expected`: exit 0 on the real tree

**Acceptance:**
- Real-tree run exit 0; finding count and final ratchet value recorded in the task report.
- Header scope line names the six roots.
- No suppression added, no ratchet raise, unless a real finding forced it (recorded with reason).

- [x] 1.3

### Task 1.4: Gate prep — lane run, sibling-ratchet sanity, docs alignment

**Files:**
- `openspec/changes/lint-deprecated-walk/tasks.md` (modified — checkboxes only, at completion)

**Steps:**
1. Run the touched crate's integration lane unfiltered: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask` (AGENTS.md COMPONENT LANES: `xtask | local | cargo test -p xtask`). Record exit code.
2. Run `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo xtask lint-test-sleep` — the sibling ratchet lint stays green (same ratchet-file shape, separate ceiling rule, no shared code): regression sanity run. Then `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo run -p xtask -- lint-no-deprecated` once more; both exit 0.
3. Check docs mentions of the lint's scope: grep `docs/`, `CONTEXT-MAP.md`, and repo `README.md` for `lint-no-deprecated` scope claims stating the old two-root scope ("crates and bridges"); if any prose states it, edit that file to the six roots and run `cd docs && mdbook test` if the edit touched `docs/src/` (doc-guide-test gate). The reviewer pre-verified: no file carries such a claim today, so the expected result is "no docs touched" recorded in the task report.
4. `bash scripts/gates-local.sh` is NOT a worker task: the mission conductor runs it as a transient `systemd-run --user --unit=gates-lint-deprecated-walk --collect` unit at the merge gate (STAGE 4), per the mission order. Worker deferral note only.
5. Mark all checkboxes `- [x]` in this file only after 1.1-1.4 acceptance criteria hold.

**Tests:**
- `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo test -p xtask`; `expected`: exit 0 (full lane, unfiltered)
- `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo xtask lint-test-sleep`; `expected`: exit 0
- `command`: `CARGO_TARGET_DIR=/home/shared/tmp/lint-deprecated-walk/target cargo run -p xtask -- lint-no-deprecated`; `expected`: exit 0

**Acceptance:**
- `cargo test -p xtask` exits 0 (lane green).
- `cargo xtask lint-test-sleep` exits 0 (sibling ratchet lint, separate ceiling rule, regression sanity).
- No doc prose states the old two-root scope (or "no docs touched" recorded).
- The gates-local deferral to the STAGE 4 conductor is recorded here.

- [x] 1.4
