# Tasks: citation-discovery-fail-closed

## scripts/xtask (lint_context_citations)

### Task 1.1: Fail-closed discovery stat probes (tests first, then fix)

**Files:**
- `scripts/xtask/src/lint_context_citations.rs` (modified)

**Steps:**
1. In the existing `mod tests` (after `lint_context_citations_discovers_context_files`),
   add the five tests specified below. Platform gating: `#[cfg(unix)]` on the ENTIRE
   function for tests 1, 2, and 4 (they use `symlink`/`PermissionsExt`); tests 3 and 5
   are portable with no cfg attribute. Follow the file's existing conventions:
   `tmp_workspace` helper, permission restore on every exit path, and
   `Result::expect_err` for error assertions (`Violation: Debug` — do NOT add a
   match-based helper).
2. RED run — record the failure shapes BEFORE the fix:
   `cargo test -p xtask --bin xtask lint_context_citations::tests::discovery_ -- --nocapture`.
   Expected: `discovery_unstatable_root_context_map_fails_naming_path` FAILS because
   the lint returns `Ok` (the false green);
   `discovery_unstatable_scan_root_fails_naming_path` FAILS with an error containing
   `cannot walk` (the walker, not discovery); the other three pass. If any failure
   differs from this, STOP and report `test-design-gap: <what>`. Do NOT touch the
   unrelated `detects_bare_tracing_field` test in `main.rs` (a pre-existing parallel-run
   flake, out of scope for this change).
3. Implement site 1 (root context map, currently
   `if ctx_map.is_file() { context_files.push(ctx_map); }`) as a three-way
   `metadata()` match:
   - `Err(e)` with `e.kind() == std::io::ErrorKind::NotFound` → skip (do not push),
   - any other `Err(e)` → `return Err(format!("Cannot stat {}: {e}", ctx_map.display()))`,
   - `Ok(md)` with `md.is_file()` → push `ctx_map`,
   - `Ok(_)` → skip (not a file).
4. Implement site 2 (scan roots, currently `if !dir.exists() { continue; }`) as a
   `metadata()` match on `workspace_root.join(dir_name)`:
   - `Err(e)` with `ErrorKind::NotFound` → `continue` (MUST be `continue`, not an
     empty arm — falling through makes WalkDir report `cannot walk` on a missing root,
     breaking absence semantics; see design.md probe),
   - any other `Err(e)` → `return Err(format!("Cannot stat {}: {e}", dir.display()))`,
   - `Ok(_)` → fall through into the unchanged WalkDir loop (no `is_dir` arm — the old
     `exists()` guard never inspected the file type).
5. Update the `lint_context_citations` doc comment (the "Discovery rule" paragraph) to
   state the fail-closed stat contract for both probes, mirroring the wording of the
   `collect_crate_src_dirs` doc comment.
6. GREEN run — the same filtered command as step 2: all five new tests pass. Then the
   full suite SERIALLY (the acceptance gate):
   `cargo test -p xtask -- --test-threads=1` — record the exact
   `unittests src/main.rs` result line (passed/failed counts) for the park report. If
   the parallel-only flake `detects_bare_tracing_field` is ever observed, do NOT fix or
   modify it; report the observation verbatim in the task result (serial runs are the
   gate).
7. Run `cargo fmt --check --all` and
   `cargo clippy -p xtask --all-targets -- -D warnings` — both exit 0. Fix any issue.

**Tests:** (executable spec — name, arrange, act, assert)

- `discovery_unstatable_root_context_map_fails_naming_path`:
  arrange: `tmp_workspace(&[("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\n"),
  ("vault/map.md", "# Map\n")])`; `std::os::unix::fs::symlink("vault/map.md",
  root.join("CONTEXT-MAP.md"))`; chmod `vault` to mode `0o000`
  (`PermissionsExt::from_mode`). Guard: probe
  `root.join("CONTEXT-MAP.md").metadata()` — if the probe SUCCEEDS, restore `vault`
  to `0o755`, `eprintln!("skipped: root context map still statable (root or
  mode-insensitive fs)")`, return (this test may self-skip); if the probe errs with a
  kind OTHER than `PermissionDenied`, restore `vault` and FAIL the test with the
  unexpected error (a skipped test is not proof). Evidence runs must be on
  unprivileged Unix with the denial ACTIVE (probe shows `PermissionDenied`).
  act: `let result = lint_context_citations(dir.path())`, then restore `vault` to
  `0o755` immediately.
  assert: `let err = result.expect_err("unstatable root context map must fail the
  lint")`; `err.contains("Cannot stat")`; `err.contains(&root.join("CONTEXT-MAP.md").display().to_string())`;
  `err.contains("Permission denied")`.
- `discovery_unstatable_scan_root_fails_naming_path`:
  arrange: `tmp_workspace(&[("CONTEXT-MAP.md", "# Map\n")])`; create BOTH fixtures
  before any chmod — `examples/blocked/` directory and `vault/real_crates/` directory;
  then `symlink("vault/real_crates", root.join("crates"))`; then chmod
  `examples/blocked` to `0o000` FIRST and `vault` to `0o000` SECOND; if the `vault`
  chmod errors, restore `examples/blocked` to `0o755` before the error propagates.
  Guard precedence — evaluate BOTH probes first, and in every guard branch restore
  BOTH directories to `0o755` before exiting: (a) if either probe errs with a kind
  OTHER than `PermissionDenied`, restore and FAIL the test with the unexpected error;
  (b) else if either probe unexpectedly SUCCEEDS, restore and skip with an `eprintln!`
  (this test may self-skip); (c) proceed past the guard ONLY when both probes report
  `PermissionDenied`. Evidence runs must be on unprivileged Unix with BOTH denials
  ACTIVE.
  act: `let result = lint_context_citations(dir.path())`, then restore `vault` and
  `examples/blocked` to `0o755` immediately.
  assert: `let err = result.expect_err("unstatable scan root must fail the lint")`;
  `err.contains("Cannot stat")`; `err.contains(&root.join("crates").display().to_string())`;
  `!err.contains("cannot walk")` — the discovery probe must fail closed before any
  walk starts (discriminates from the walker error the unchanged binary produces, and
  from the collector backstop).
- `discovery_absent_roots_still_pass`:
  arrange: `tmp_workspace(&[])` (no `CONTEXT-MAP.md`, no scan roots).
  act: `lint_context_citations(dir.path())`.
  assert: `Ok(v)` with `v.is_empty()` — `NotFound` stays legitimate absence.
- `discovery_symlinked_root_context_map_to_readable_file_is_discovered`:
  arrange: `tmp_workspace(&[("map-target.md", "[x](./nowhere.md)\n"),
  ("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\n")])`;
  `symlink("map-target.md", root.join("CONTEXT-MAP.md"))`.
  act: `let v = lint_context_citations(dir.path()).expect("lint runs")`.
  assert: exactly one violation; `v[0].file == "CONTEXT-MAP.md"` (workspace-relative);
  `v[0].snippet.starts_with("[path]")` — proves the symlinked map was discovered and
  processed (symlink resolution preserved).
- `discovery_clean_workspace_still_passes`:
  arrange: `tmp_workspace(&[("CONTEXT-MAP.md", "Map.\n"),
  ("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\n")])`.
  act: `lint_context_citations(dir.path())`.
  assert: `Ok(v)` with `v.is_empty()`.

**Acceptance:**
- RED evidence recorded (step 2 failure shapes) and GREEN evidence recorded from
  `cargo test -p xtask --bin xtask lint_context_citations::tests::discovery_ --
  --nocapture` — tests 1 and 2 ran with both denial fixtures ACTIVE (no skip lines in
  the output); a skip of either denial test must be reported as
  `evidence-blocked: <test> skipped` in the task result, not silently accepted. Only
  tests 1 and 2 may self-skip; tests 3, 4, 5 have no skip path.
- `cargo test -p xtask -- --test-threads=1` exits 0 with the recorded
  `unittests src/main.rs` result line.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- No changes outside `scripts/xtask/src/lint_context_citations.rs`; no new
  dependencies in `scripts/xtask/Cargo.toml` or `Cargo.toml`; the unrelated
  `detects_bare_tracing_field` test is untouched.

- [x] 1.1

### Task 1.2: Real-repo verification and evidence recording

**Files:**
- `openspec/changes/citation-discovery-fail-closed/design.md` (modified — evidence
  appendix only)

**Steps:**
1. Run `cargo xtask lint-context-citations` from the worktree root (real repo). The
   real repo has a statable root `CONTEXT-MAP.md` and statable scan roots, so the
   expected output is `lint-context-citations: OK (0 violations)` and exit 0. If it
   reports violations or an error, STOP and report `real-repo-regression: <output>`.
2. Run `cargo test -p xtask -- --test-threads=1` and record the exact
   `unittests src/main.rs` summary — the `test result: ok.` line printed under the
   `Running unittests src/main.rs` heading (Cargo emits one summary per target, so
   this named line is the park-report count).
3. Run `openspec validate citation-discovery-fail-closed --type change --json` and
   capture `valid: true` BEFORE touching design.md (the evidence appendix below
   changes the plan hash, unlike checkbox ticks, so validation must pass on the
   blessed bytes first — the STAGE 4 pre-archive validation re-runs later as a safety
   net).
4. Append a short `## Implementation evidence` section to `design.md` in ONE edit
   (single write, no further design.md changes afterward) recording: the real-repo
   lint output line, the `unittests src/main.rs` result line, the
   `valid: true` validate result, and the note that only tests 1 and 2 self-skip under
   root/mode-insensitive filesystems via the guarded probe (tests 3-5 have no skip
   path).

**Tests:**
- (no new tests — verification task; evidence recorded in design.md)

**Acceptance:**
- `cargo xtask lint-context-citations` exits 0 with `OK (0 violations)`.
- `cargo test -p xtask -- --test-threads=1` exits 0; the `unittests src/main.rs`
  summary recorded in `design.md`.
- `openspec validate citation-discovery-fail-closed --type change --json` reports
  `valid: true`.
- `design.md` diff contains only the evidence appendix, appended in a single edit.

- [x] 1.2
