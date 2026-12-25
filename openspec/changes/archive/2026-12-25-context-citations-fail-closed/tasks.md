# Tasks: context-citations-fail-closed

## scripts/xtask (lint_context_citations.rs)

### Task 1.1: Fail-closed collectors — Result signatures, shared walker, fallible metadata, doc comment, direct unit tests

**Files:**
- `scripts/xtask/src/lint_context_citations.rs` (modified)

**Steps:**
1. Change `fn parse_crate_items(src_dir: &Path) -> Vec<syn::Item>` (~:115) to
   `fn parse_crate_items(src_dir: &Path) -> Result<Vec<syn::Item>, String>`.
   Replace the `!src_dir.is_dir()` early-return with a fallible guard:
   `match src_dir.metadata() { Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()), Err(e) => return Err(format!("Cannot stat {}: {e}", src_dir.display())), Ok(md) if !md.is_dir() => return Ok(Vec::new()), Ok(_) => {} }`
   (genuinely absent dir stays a legitimate empty result; a stat error other
   than NotFound is a hard error naming the path).
2. Route the walk loop through
   `crate::walk::propagate_walk_errors(src_dir, WalkDir::new(src_dir).follow_links(false).into_iter())`
   (pass `src_dir` directly, as the existing call at ~:933 does — no
   `to_path_buf()` temporaries)
   and propagate entries with `?`. Replace the per-entry
   `if !path.is_file() { continue; }` with a check ordered
   extension-FIRST (a non-`.rs` entry must never be stat'ed — a
   self-looping `unrelated.txt` passes the baseline lint and must keep
   passing, not abort with `ELOOP`), then symlink-preserving (plan-gate
   -verified: the pre-fix binary resolves types defined through symlinked
   src files, so dropping them would change happy-path behavior):
   `if path.extension().and_then(|e| e.to_str()) != Some("rs") { continue; }`
   then `let ft = entry.file_type();` — `ft.is_file()` → proceed (dirent,
   stat-free); `ft.is_symlink()` → `match path.metadata() { Ok(md) if md.is_file() => proceed, Ok(_) => continue, Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue, Err(e) => return Err(format!("Cannot stat {}: {e}", path.display())) }`
   (fallible target metadata; dangling symlink stays a skip exactly as
   today's `is_file()` skip; symlink-to-dir stays a skip); anything else →
   `continue`. Do NOT enable directory-symlink following: walkdir
   `follow_links(false)` is unchanged. Replace
   the two silent `continue` arms:
   `read_to_string` failure → `return Err(format!("Cannot read {}: {e}", path.display()))`;
   `syn::parse_file` failure → `return Err(format!("Cannot parse {}: {e}", path.display()))`
   (bind the error so `{e}` carries the syn message).
3. Change `fn collect_crate_src_dirs(workspace_root: &Path) -> Vec<PathBuf>`
   (~:1034) to `-> Result<Vec<PathBuf>, String>`. Replace the
   `!scan_root.exists() → continue` guard with a fallible match:
   `match scan_root.metadata() { Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue, Err(e) => return Err(format!("Cannot stat {}: {e}", scan_root.display())), Ok(md) if !md.is_dir() => continue, Ok(_) => {} }`
   (permission error on the scan root is a hard error, not absence). Keep
   the `filter_entry(|e| !is_excluded_dir(e, workspace_root))` filter and
   the dirent-based `entry.file_type().is_dir()` unchanged. Replace
   `if src.is_dir() { src_dirs.push(src); }` with a fallible match:
   `match src.metadata() { Err(e) if e.kind() == std::io::ErrorKind::NotFound => {} (not a crate root), Err(e) => return Err(format!("Cannot stat {}: {e}", src.display())), Ok(md) if md.is_dir() => src_dirs.push(src), Ok(_) => {} }`
   (a `src/` reachable only through an unreadable ancestor is a hard error,
   not a silent drop — plan-gate-reproduced false green). Route the walk
   through `crate::walk::propagate_walk_errors(&scan_root, …)`
   (`scan_root` is a `PathBuf` — pass `&scan_root`, no `to_path_buf()`
   temporaries)
   and propagate with `?`; return `Ok(src_dirs)`.
4. Thread the caller (~:962-966):
   `for src_dir in collect_crate_src_dirs(workspace_root)? { let items = parse_crate_items(&src_dir)?; … }`
   (the enclosing `lint_context_citations` already returns
   `Result<Vec<Violation>, String>`; `main.rs` ~:591 already maps `Err` →
   exit 1 — no wiring change).
5. Rewrite the doc comment above `parse_crate_items` (~:110-114): delete the
   best-effort wording ("Unreadable or unparseable files are silently
   skipped — the citation lint is a best-effort cross-reference…") and state
   the fail-closed contract: walk errors propagate via the shared walker;
   stat, read, and parse failures are hard errors naming the affected path;
   absent optional dirs remain legitimate skips; the workspace
   compiles, so a `syn` parse failure means the toolchain is behind and must
   be upgraded, not bypassed. Also update the `collect_crate_src_dirs` doc
   comment to note it returns `Result`, propagates walk errors, and never
   lets a stat error masquerade as absence.
6. Add the eight unit tests below inside the existing
   `#[cfg(test)] mod tests`
   (reuse the existing `tmp_workspace` helper; add `use std::os::unix::fs::PermissionsExt`
   under `#[cfg(unix)]` where needed; follow the root-skip pattern of
   `walk.rs::unix_unreadable_dir_is_err`: attempt the restricted operation,
   and if it unexpectedly succeeds, restore permissions and return early
   with an `eprintln!("skipped: …")`; restore permissions BEFORE the
   assertions in every permission test, so a failed assert cannot strand a
   mode-000 dir inside the `TempDir` and block its cleanup).

**Tests:**
- `parse_crate_items_walk_error_is_err`: arrange — `tmp_workspace(&[])` plus
  `crates/alpha/src/` (with a parseable `lib.rs`) and
  `crates/alpha/src/locked/` created with mode 000; skip when running as
  root (probe `read_dir` succeeds → restore 0755, early return); act —
  `parse_crate_items(src)`; restore 0755; assert — result is `Err` whose
  message contains `"cannot walk"` and `"locked"`. `#[cfg(unix)]`.
- `parse_crate_items_read_error_is_err`: arrange —
  `tmp_workspace(&[("crates/alpha/src/lib.rs", "pub struct A;\n")])`, then
  chmod `lib.rs` to 000; skip when `read_to_string` still succeeds (root);
  act — `parse_crate_items(src)`; restore 0644; assert — `Err` containing
  `"Cannot read"` and `"lib.rs"`. `#[cfg(unix)]`.
- `parse_crate_items_parse_error_is_err`: arrange —
  `tmp_workspace(&[("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\nthis is not rust ::: <<<\n")])`;
  act — `parse_crate_items(src)`; assert — `Err` containing `"Cannot parse"`
  and `"lib.rs"`.
- `parse_crate_items_clean_tree_is_ok`: arrange —
  `tmp_workspace(&[("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\nimpl AlphaWidget { pub fn render(&self) {} }\n")])`;
  act — `parse_crate_items(src)`; assert — `Ok(items)` with at least one
  item.
- `collect_crate_src_dirs_walk_error_is_err`: arrange —
  `tmp_workspace(&[])` plus `crates/alpha/src/` (with a `lib.rs`) and
  `crates/locked/` chmod 0o111 (execute-only; e_opus deviation ruling on
  mission 832: with mode 000 the loop body's `locked/src` stat fails with
  EACCES before the walker's `read_dir` descent, so 0o111 lets that stat
  resolve to NotFound and the walk's `read_dir` failure — `cannot walk` —
  is what the test sees; test-mechanics inline fix, code and assertions
  unchanged); skip when running as root (`read_dir`
  succeeds → restore, early return); act —
  `collect_crate_src_dirs(dir.path())`; restore 0755; assert — `Err`
  containing `"cannot walk"` and `"locked"`. `#[cfg(unix)]`.
- `collect_crate_src_dirs_inaccessible_scan_root_is_err`: arrange —
  `tmp_workspace(&[("CONTEXT-MAP.md", "Map.\n")])` plus `crates/`
  (containing nothing — the stat of `crates/` itself is the target), then
  chmod the ANCESTOR (the tempdir root) to 000 — mode 000 on `crates/`
  itself does NOT block `stat("…/crates")` (verified as non-root by the
  plan gate); only locking an ancestor makes `scan_root.metadata()` return
  `PermissionDenied`; skip when `crates/metadata()` still succeeds (root →
  restore 0755 on the root, early return); act —
  `collect_crate_src_dirs(dir.path())`; restore 0755 on the tempdir root;
  assert — the metadata call returned `PermissionDenied` and the collector
  returned `Err` containing `"Cannot stat"` and the full `crates/` path.
  `#[cfg(unix)]`.
- `parse_crate_items_symlinked_rs_file_is_parsed`: arrange —
  `tmp_workspace(&[("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\n")])`
  plus `crates/alpha/real/` containing `linked.rs` with
  `pub struct Linked;\n`, and `crates/alpha/src/linked.rs` as a symlink to
  `../real/linked.rs` (`std::os::unix::fs::symlink`); also add
  `crates/alpha/src/unrelated.txt` as a symlink LOOP pointing at itself
  (create the empty target first, then
  `std::os::unix::fs::symlink("unrelated.txt", &src.join("unrelated.txt"))`)
  — it is not an `.rs` file, so the extension filter must skip it before
  any stat and the test proves no `ELOOP` abort; act —
  `parse_crate_items(src)`; assert — `Ok(items)` where `type_exists(&items,
  "Linked")` is true (symlinked `.rs` files remain part of the symbol
  table — preserves pre-fix behavior; regression for the plan-gate finding
  that a dirent-only check would silently drop them, and for the
  extension-before-symlink ordering that keeps non-`.rs` loops harmless).
  `#[cfg(unix)]`.
- `collect_crate_src_dirs_unreachable_src_symlink_is_err`: arrange —
  `tmp_workspace(&[])` plus `crates/alpha/vault/` (mode 000) containing
  `real_src/` with a parseable `lib.rs`, and
  `crates/alpha/src` as a symlink to `crates/alpha/vault/real_src`
  (`std::os::unix::fs::symlink`); skip when the symlink still resolves
  (root → remove symlink, restore 0755, early return); act —
  `collect_crate_src_dirs(dir.path())`; remove symlink and restore 0755;
  assert — `Err` containing `"Cannot stat"` and `"src"` (pre-fix this was a
  silent drop: `is_dir()` → false → crate vanished from the symbol table).
  `#[cfg(unix)]`.
- Mechanics notes (e_opus deviation ruling, mission 832 — test-arrange only,
  code and assertions unchanged): (1)
  `collect_crate_src_dirs_walk_error_is_err` uses mode 0o111 per the note on
  that test. (2) `parse_crate_items_symlinked_rs_file_is_parsed` creates the
  self-loop symlink directly (`std::fs::symlink` cannot replace an existing
  path, so the "create target first" wording is impossible); the asserted
  semantics are unchanged.
- Regression proof obligation: on pre-fix code all eight tests fail to
  compile (`Vec` has no `Err`), which is the expected red state of the
  fail-closed contract; after this task all pass.

**Acceptance:**
- `cargo test -p xtask parse_crate_items` and `cargo test -p xtask
  collect_crate_src_dirs` exit 0 with the eight new tests passing.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-context-citations` on the real repo still prints
  `OK (0 violations)` (happy path unchanged).

- [x] 1.1

### Task 1.2: End-to-end lint regression tests + legacy fixture repairs

**Files:**
- `scripts/xtask/src/lint_context_citations.rs` (modified, `mod tests` only)

**Steps:**
1. Add the six end-to-end tests below to `#[cfg(test)] mod tests`, using
   `lint_context_citations(dir.path())` and the existing `tmp_workspace`
   helper. Root-skip pattern as in Task 1.1; restore permissions BEFORE the
   assertions in every permission test.
2. Repair the legacy fixtures so the pre-existing tests they belong to are
   no longer vacuous (plan-gate finding: the external-type skip made three
   resolve tests pass without exercising resolution, and the fenced-code
   fixture never had a maskable symbol):
   - `check_symbols_trait_impl_resolves` (~:1301): prepend
     `parse_item("struct Producer;")` to `own_items` so
     `Producer` exists and `` `Producer::poll_ready` `` exercises
     `method_in_impl_for_type` instead of the external skip.
   - `check_symbols_generic_trait_impl_resolves` (~:1311): prepend
     `parse_item("struct Producer;")` the same way.
   - `check_symbols_direct_impl_resolves` (~:1329): prepend
     `parse_item("struct RouteErrorHandler;")`.
   - `mask_fenced_code_excludes_from_all_rules` (~:1700): change the fenced
     line `// also see config.rs:99 for context` neighborhood to include a
     backtick-quoted definition token, e.g. replace
     `let s: struct Fake = todo!();` with `let s = todo!(); // cites
     `struct Fake` here` so `check_symbols_src` would flag it if masking
     failed (`struct <Ident>` definition form always flags when absent —
     no external skip); the masked assertion then proves fencing.
3. Run the full lane and record counts (baseline pre-change: 924 passed /
   0 failed; expected after: 924 + 14 new = 938 passed / 0 failed; record the
   actual numbers in the task report).
4. Run `cargo xtask lint-context-citations` against the real repo and
   confirm no new failures.

**Tests:**
- `unparseable_src_file_fails_lint_naming_file`: arrange —
  `tmp_workspace(&[("CONTEXT-MAP.md", "Map cites `AlphaWidget::render`.\n"),
  ("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\nimpl AlphaWidget { pub fn render(&self) {} }\nthis is not rust ::: <<<\n")])`;
  act — `lint_context_citations(dir.path())`; assert — `Err` whose message
  contains `"lib.rs"` and `"Cannot parse"`. (Pre-fix behavior, probe-proven
  2026-12-25 against the real binary: `OK (0 violations)`, exit 0 — this is
  the false green.)
- `stale_method_citation_aborts_when_defining_crate_unparseable`: arrange —
  same shape but `lib.rs` defines `AlphaWidget` WITHOUT `render` plus
  trailing garbage (`pub struct AlphaWidget;\nthis is not rust ::: <<<\n`);
  act — `lint_context_citations(dir.path())`; assert — `Err` containing
  `"lib.rs"`; explicitly NOT `Ok(_)` (pre-fix, the citation was skipped as
  external and the lint printed OK; with the file parseable, the same
  citation would yield a `[symbol]` violation).
- `unreadable_src_file_fails_lint`: arrange —
  `tmp_workspace(&[("CONTEXT-MAP.md", "Map cites `AlphaWidget::render`.\n"),
  ("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\nimpl AlphaWidget { pub fn render(&self) {} }\n"),
  ("crates/alpha/src/secret.rs", "pub struct Secret;\n")])`, chmod
  `secret.rs` to 000; skip when `read_to_string` succeeds (root); act —
  `lint_context_citations(dir.path())`; restore 0644; assert — `Err`
  containing `"secret.rs"`. `#[cfg(unix)]`.
- `walk_error_scan_root_fails_lint_end_to_end`: arrange —
  `tmp_workspace(&[("CONTEXT-MAP.md", "Workspace map.\n")])` plus
  `crates/locked/` chmod 000 (empty dir); skip when running as root
  (`read_dir` on it succeeds → restore 0755, early return); act —
  `lint_context_citations(dir.path())`; restore 0755; assert — `Err`
  containing `"cannot walk"` and `"locked"` (owns the e2e conjunct for the
  scan-root walk shape); `#[cfg(unix)]`.
- `walk_error_src_tree_fails_lint_end_to_end`: arrange —
  `tmp_workspace(&[("CONTEXT-MAP.md", "Workspace map.\n")])` plus
  `crates/alpha/src/` (with a parseable `lib.rs`) and
  `crates/alpha/src/locked/` chmod 000; skip when running as root (probe
  `read_dir` succeeds → restore, early return); act —
  `lint_context_citations(dir.path())`; restore 0755; assert — `Err`
  containing `"cannot walk"` and `"locked"` naming the affected path inside
  the src tree (owns the e2e conjunct for the src-tree walk shape);
  `#[cfg(unix)]`.
- `clean_workspace_still_passes`: arrange —
  `tmp_workspace(&[("CONTEXT-MAP.md", "Map cites `struct AlphaWidget` and `AlphaWidget::render`.\n"),
  ("crates/alpha/src/lib.rs", "pub struct AlphaWidget;\nimpl AlphaWidget { pub fn render(&self) {} }\n"),
  ("crates/alpha/src/secret.rs", "pub struct Secret;\n")])` with
  `secret.rs` readable (0644); the `struct AlphaWidget` definition-form
  citation is load-bearing: it ALWAYS flags when the symbol table is empty
  (no external skip), so the test cannot pass vacuously via an
  empty-collection silent skip; act —
  `lint_context_citations(dir.path())`; assert — `Ok(violations)` with
  `violations.is_empty()`.

**Acceptance:**
- `cargo test -p xtask` exits 0, all tests green — including the four
  repaired legacy fixtures —; report states passed/failed
  counts vs the 924 baseline.
- `cargo xtask lint-context-citations` on the real repo exits 0 with no new
  failures.
- `cargo clippy -p xtask --all-targets -- -D warnings` and
  `cargo fmt --check --all` exit 0.
- Every delta scenario in `specs/lint-context-citations/spec.md` is either
  exercised by a new test (scenarios: unparseable file, unreadable file,
  stale-citation abort, both walk-error collectors, inaccessible scan
  root/src dir, walk-error e2e for scan root AND src tree, clean pass) or
  covered by pre-existing passing tests, with the four repaired fixtures
  now exercising resolution/masking for real (symbol-resolution scenarios
  1-9) — cite
  the mapping in the task report.

- [x] 1.2
