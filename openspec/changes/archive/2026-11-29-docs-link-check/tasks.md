# Tasks: docs-link-check

Single-phase change. The spec is blessed at `.bless.json` (kind `spec`, hash
`4658068b`). Do not edit `openspec/changes/docs-link-check/**` from a task;
those artifacts are frozen.

## xtask checker

### Task 1.1: Checker core — walk, mask, extract links, resolve paths

**Files:**
- `scripts/xtask/src/lint_doc_links.rs` (new)
- `scripts/xtask/src/main.rs` (modified: `mod lint_doc_links;`, the
  `LintDocLinks` clap variant, and its dispatch arm)

**Steps:**
1. Create `lint_doc_links.rs` with a module doc comment that names
   `mdbook-adrs.py` as the source of the `^\d{4}-.*\.md$` publish rule and
   mdBook 0.5.2 as the source of the anchor algorithm.
2. Define `pub(crate) struct Report { pub pages: usize, pub links: usize, pub violations: Vec<crate::Violation> }`.
3. Define `pub(crate) fn lint_doc_links(workspace_root: &Path) -> Result<Report, String>`:
   - `src = workspace_root.join("docs/src")`; walk it with
     `walkdir::WalkDir`, map errors through `crate::walk::propagate_walk_errors`
     (a missing `docs/src` is `Err` whose message starts `cannot walk`);
   - keep only `.md` files, sort paths;
   - for each file: read to `String` (an unreadable file is `Err`), keep the
     original text for headings, and `mask_fenced_blocks` then
     `mask_inline_code` it for link extraction. Both masks replace bytes with
     spaces and preserve every newline, so line numbers stay accurate;
   - page path is the file path relative to `src` with `/` separators
     (`SUMMARY.md` has page directory `""`).
4. `mask_fenced_blocks`: line-based scanner for `` ``` `` / `~~~` openers
   (0–3 leading spaces) and closers (same char, at least the opener length,
   only trailing whitespace). Blank every line from opener through closer.
5. `mask_inline_code`: blank matches of `` `[^`\n]*` `` with spaces.
6. Hoist a `OnceLock<Regex>` for the inline link pattern
   `\[([^\]]*)\]\(([^)\s]+)\)`; capture the target only.
7. For each match, compute `line = 1 + text[..match.start()].matches('\n').count()`.
   Skip a target when it matches `^[A-Za-z][A-Za-z0-9+.-]*:` (scheme) or starts
   with `/` (site-absolute).
8. Split the target at the first `#`: `(path_part, anchor)`. If `path_part`
   is empty, leave it for Task 1.2. Otherwise increment `links` and resolve:
   - `resolve_book_path(page_path, path_part) -> Option<String>`: split both on
     `/`, drop `""` and `.` segments, `..` pops one segment (an empty stack
     means escape); join with `/`. `None` means the target escapes the book.
   - `None` -> push violation with
     `snippet = format!("escapes-book: {target}")`.
   - Else `resolve_target(workspace_root, &book_path) -> Option<PathBuf>`:
     - `adr/index.md` -> `Some(docs/adr/index.md)` (a virtual path; the
       preprocessor generates that page, so no file is required);
     - `adr/<rest>` where `<rest>` is 4 ASCII digits, `-`, any text, `.md`
       -> `Some(docs/adr/<rest>)` but only if that file exists;
     - anything else -> `Some(docs/src/<book_path>)` if it exists;
     - otherwise `None` -> `snippet = format!("missing-file: {target}")`.
     A `docs/adr/` file that does not match the pattern (for example
     `IMPORTANT-FINDINGS-SUMMARY.md`) is `None` even when the file exists.
     Call it as `if resolve_target(..).is_none() { ... }` in Task 1.1; do not
     declare an enum whose payload Task 1.2 has not read yet (`dead_code` is
     denied by `-D warnings`).
9. `Violation.file` is `format!("docs/src/{page_path}")`, `.line` as computed,
   `.snippet` as above. Append in walk order, which is deterministic.
10. Add the `LintDocLinks` clap variant to `main.rs` with the doc comment
    “Check every relative Markdown link, anchor, and SUMMARY entry under
    `docs/src`. Exits 1 on a violation.”
11. Add the dispatch arm, following the `LintContextCitations` shape:
    - `Ok(report) if report.violations.is_empty()`: print
      `lint-doc-links: OK ({links} relative links in {pages} pages)`;
    - `Ok(report)`: print `DOC-LINK VIOLATIONS ({n} found):`, then for each
      `println!("  {}:{}  {}", v.file, v.line, v.snippet.trim())`, then
      `eprintln!("\nlint-doc-links: FAILED")` and `exit(1)`;
    - `Err(e)`: `eprintln!("lint-doc-links error: {e}")` and `exit(2)`.
    Use the existing `workspace_root_or_exit()` helper.
12. Implement the three tests below with a fixture helper:
    `fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir` creates each
    repo-relative path (parent dirs included) under a fresh temp root and
    returns the guard.

**Tests:** (executable spec)
- `missing_target_file_is_a_violation`: fixture
  `docs/src/index.md` = `# Index\n\n[x](missing.md)\n[y](adr/IMPORTANT-FINDINGS-SUMMARY.md)\n`,
  `docs/adr/IMPORTANT-FINDINGS-SUMMARY.md` = `# Not published\n` → call
  `lint_doc_links(root)` → assert exactly 2 violations; first has
  `line == 3`, `file == "docs/src/index.md"`, snippet equals
  `missing-file: missing.md`; second has `line == 4`, snippet equals
  `missing-file: adr/IMPORTANT-FINDINGS-SUMMARY.md`. Command:
  `cargo test -p xtask missing_target_file_is_a_violation`.
- `summary_entry_pointing_nowhere_is_a_violation`: fixture
  `docs/src/SUMMARY.md` = `# Summary\n\n- [Missing](missing.md)\n` → assert
  exactly 1 violation with `file == "docs/src/SUMMARY.md"`, `line == 3`,
  snippet contains `missing.md`. Command:
  `cargo test -p xtask summary_entry_pointing_nowhere_is_a_violation`.
- `relative_path_escaping_docs_src_is_a_violation`: fixture
  `docs/src/index.md` = `# Index\n\n[x](../adr/0001-example.md)\n`,
  `docs/adr/0001-example.md` = `# ADR\n` → assert exactly 1 violation with
  `line == 3`, snippet equals `escapes-book: ../adr/0001-example.md`.
  Command:
  `cargo test -p xtask relative_path_escaping_docs_src_is_a_violation`.

**Acceptance:**
- `cargo fmt --check` passes for the touched crate.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- The three named tests pass; no other test regresses.

- [x] 1.1

### Task 1.2: Anchor support — mdBook heading ids and anchor violations

**Files:**
- `scripts/xtask/src/lint_doc_links.rs` (modified)

**Steps:**
1. Add `heading_ids(markdown: &str) -> BTreeSet<String>`. Mask fenced blocks
   first (inline code content stays). For each line matching
   `^ {0,3}(#{1,6})[ \t]+(.*?)[ \t]*$`, compute the base slug, then append
   `-1`, `-2`, and the next integer for each repeat, in document order (first
   keeps the bare slug). Return the set.
2. Add `slugify_heading(text: &str) -> String` in this order:
   - replace inline links/images `!?\[([^\]]*)\]\([^)]*\)` with their text;
   - remove HTML tags `<[^>]+>`;
   - smart punctuation: every run of two or more `-` and every `...` becomes
     `\u{2014}` / `\u{2026}` (these characters are then dropped);
   - lowercase;
   - keep Unicode alphanumerics, `-`, `_`, and whitespace; replace each
     whitespace character with `-`; keep leading/trailing dashes exactly as
     produced (mdBook does).
3. In the link loop, handle two cases:
   - empty `path_part` with an `anchor`: the target is the current page; check
     the anchor against `heading_ids(original_text_of_this_page)`;
   - non-empty path with `anchor`: use `resolve_target` again (or carry its
     `PathBuf` from Task 1.1). If the book path is `adr/index.md`, the only
     id is `architecture-decision-records`; otherwise, when the target name
     ends `.md`, check against that file's `heading_ids`; non-Markdown
     targets are not checked.
   - Missing anchor ->
     `snippet = format!("missing-anchor: {target}")`, same line.
4. Implement the three tests below.

**Tests:** (executable spec)
- `missing_anchor_is_a_violation`: fixture `docs/src/index.md` =
  `# Index\n\n[x](other.md#removed)\n`, `docs/src/other.md` =
  `# Other\n\n## Present\n` → assert exactly 1 violation at line 3 whose
  snippet equals `missing-anchor: other.md#removed`. Command:
  `cargo test -p xtask missing_anchor_is_a_violation`.
- `valid_relative_links_and_anchors_pass`: fixture:
  - `docs/src/index.md`:
    `# Index\n\n[a](other.md)\n[b](./other.md)\n[c](other.md#the-redis-del-action)\n[d](sub/page.md)\n[e](#same-page)\n[f](adr/0001-example.md)\n[i](adr/index.md#architecture-decision-records)\n\n## Same page\n\n```\n[broken](nope.md)\n```\n\nInline `[broken](nope.md)` is prose.\n`
  - `docs/src/other.md`: `# Other\n\n## The \`redis:\` del action\n`
  - `docs/src/sub/page.md`:
    `# Sub\n\n## Consumer\n\n## Consumer\n\n[g](../adr/0001-example.md#decision)\n[h](page.md#consumer-1)\n`
  - `docs/adr/0001-example.md`: `# ADR\n\n## Decision\n`
  → assert `violations.is_empty()`, `pages == 3` and `links == 8` (index:
  a, b, c, d, f, i; sub/page: g, h; `#same-page` is an anchor, not a path
  link). Command:
  `cargo test -p xtask valid_relative_links_and_anchors_pass`.
- `slugify_heading_matches_mdbook_probe`: assert the four probed pairs:
  `doTry vs route-level error_handler` -> `dotry-vs-route-level-error_handler`;
  `` `cache_peek` / stale-on-miss policy `` -> `cache_peek--stale-on-miss-policy`;
  `A & B (C)` -> `a--b-c`; `a--b` -> `ab`. Command:
  `cargo test -p xtask slugify_heading_matches_mdbook_probe`.

**Acceptance:**
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- All three named tests pass, and Task 1.1's tests still pass.

- [x] 1.2

### Task 1.3: CLI integration tests for the exit contract

The command and dispatch arm exist from Task 1.1. This task only adds the
integration tests; `CARGO_BIN_EXE_xtask` is available to `tests/` targets, not
to unit tests inside `src/`.

**Files:**
- `scripts/xtask/tests/lint_doc_links_cli.rs` (new)

**Steps:**
1. Create the test file. Both fixtures must satisfy `find_workspace_root_from`:
   a `Cargo.toml` containing `[workspace]` AND a `bridges/` directory (an
   empty dir is enough).
2. Build the runner with
   `Command::new(env!("CARGO_BIN_EXE_xtask"))` and
   `.args(["lint-doc-links"]).current_dir(root).output()`.

**Tests:** (executable spec)
- `lint_doc_links_cli_reports_findings`: temp dir with
  `Cargo.toml` = `[workspace]\n`, `bridges/` created, and
  `docs/src/index.md` = `# Index\n\n[x](missing.md)\n`; run the command →
  assert exit code 1, stdout contains `DOC-LINK VIOLATIONS (1 found)` and
  `docs/src/index.md:3`, and `missing-file: missing.md`; stderr contains
  `lint-doc-links: FAILED`. Command:
  `cargo test -p xtask lint_doc_links_cli_reports_findings`.
- `lint_doc_links_cli_exits_2_without_docs_src`: temp dir with
  `Cargo.toml` = `[workspace]\n` and `bridges/` created, no `docs/` → same
  invocation → exit code 2, stderr contains `lint-doc-links error:`,
  `cannot walk`, and `docs/src`. Command:
  `cargo test -p xtask lint_doc_links_cli_exits_2_without_docs_src`.

**Acceptance:**
- `cargo test -p xtask` passes.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- On the real worktree, `cargo xtask lint-doc-links` exits 1 and prints the
  two `sql-transactions.md` findings from the design (they are fixed in
  Task 2.1).

- [x] 1.3

## Documentation

### Task 2.1: Fix the two dead links, add the current-tree test, document the gate

**Files:**
- `docs/src/sql-transactions.md` (modified, lines 17 and 165)
- `docs/src/contributing.md` (modified)
- `scripts/xtask/src/lint_doc_links.rs` (modified: one test)

**Steps:**
1. Add the `current_tree_reports_its_real_count` test FIRST and run it; it
   must fail with exactly 2 violations, both `sql-transactions.md` and both
   with `snippet == "escapes-book: ../adr/..."`, before step 2.
2. Change `[ADR-0101](../adr/0101-transacted-block-surface.md)` to
   `[ADR-0101](adr/0101-transacted-block-surface.md)` and
   `[ADR-0099](../adr/0099-idempotent-reservation-semantics.md)` to
   `[ADR-0099](adr/0099-idempotent-reservation-semantics.md)`. Both pages are
   at the book root, so the `adr/` path is correct; do not touch any other
   link.
3. In `docs/src/contributing.md`, under “Build the book locally”, add one
   short paragraph: `mdbook build` and `mdbook test` do not fail on a missing
   relative link; run `cargo xtask lint-doc-links` before pushing. State that
   it checks page files, heading anchors, and `SUMMARY.md` entries, and that a
   target must stay inside the book (ADR pages under `docs/adr/` are the one
   allowed directory outside `docs/src/`).
4. Implement the test: `root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")`
   (canonicalize it); call `lint_doc_links(&root)`; assert
   `report.violations.is_empty()` with `{:#?}` in the message; assert
   `report.pages >= 154` and `report.links >= 847` with the actual values in
   the message.

**Tests:** (executable spec)
- `current_tree_reports_its_real_count`: workspace root as above → zero
  violations, `pages >= 154`, `links >= 847`. Command:
  `cargo test -p xtask current_tree_reports_its_real_count`. Expected: fails
  before step 2 with exactly the two `sql-transactions.md` findings; passes
  after step 2.
- `sql_transactions_links_render_inside_the_book`: `mdbook build docs` exits 0
  and `grep -o 'href="adr/0101-transacted-block-surface.html"' docs/book/sql-transactions.html`
  prints exactly one match; `grep -c 'href="../adr/' docs/book/sql-transactions.html`
  prints `0` (grep's exit status is 1 when the count is 0; that status is
  expected and is not a test failure). Command: `cd docs && mdbook build`
  then the two greps from the worktree root.
- `mdbook_test_passes`: `cd docs && mdbook test` exits 0.

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0 with an `OK` line reporting at least
  847 relative links and at least 154 pages.
- The two doc links are the only content changes in `docs/src/sql-transactions.md`.
- `cargo test -p xtask` passes.

- [x] 2.1

## Gate wiring

### Task 3.1: Register the gate, add the CI step, extend parity to 3 gates

**Files:**
- `AGENTS.md` (modified)
- `.github/workflows/ci.yml` (modified)
- `scripts/xtask/src/lint_gate_parity.rs` (modified)
- `scripts/xtask/src/main.rs` (modified: the `LintGateParity` clap doc
  comment lists `clippy` and `doc-build`; append `lint-doc-links`)

**Steps:**
1. `AGENTS.md` `## QUALITY GATES`: insert after the `lint-context-citations`
   entry:
   ```
   - name: lint-doc-links
     run: cargo xtask lint-doc-links
   ```
2. Change the `doc-guide-test` comment to
   `- name: doc-guide-test   # mdbook build/test only; links are lint-doc-links; only when docs/** changed`
   (keep the `- name:` text byte-identical for the parser).
3. `.github/workflows/ci.yml`, `quality` job: insert after the
   `lint-context-citations` step:
   ```
         - name: lint-doc-links
           run: cargo xtask lint-doc-links
   ```
4. `lint_gate_parity.rs`:
   - change `PARITY_GATES` to a 3-element array and append
     `("lint-doc-links", ".github/workflows/ci.yml", "quality", "lint-doc-links")`;
   - update the module and const doc comments to say three gates and name the
     new mapping;
   - in `main.rs`, append `lint-doc-links` to the `LintGateParity` clap doc
     comment list that currently names `clippy` and `doc-build`.
5. Parity unit-test fixtures: in `registry()` add the `lint-doc-links` entry
   BETWEEN clippy and doc-build (so `registry_without_doc_build` still keeps
   it); in `ci_yml()` add the matching step between `{CLIPPY_STEP}` and the
   `- name: lint-unwrap` step.
6. Extend `clean_tree_passes` to also assert
   `parity_gate_count() == 3`. Extend `missing_mapped_step_fails` with a
   variant C built as
   `ci_yml().replace("      - name: lint-doc-links\n        run: cargo xtask lint-doc-links\n", "")`
   and assert exactly one violation containing
   `MISMATCH gate 'lint-doc-links' (.github/workflows/ci.yml)` and
   `mapped workflow step 'quality' / 'lint-doc-links' is missing`.

**Tests:** (executable spec)
- `clean_tree_passes`: fixture parity holds and the gate count is 3 → empty
  violations. Command: `cargo test -p xtask clean_tree_passes`.
- `missing_mapped_step_fails`: variants A (clippy), B (doc-build registry
  missing), C (lint-doc-links step missing) each yield the named single
  violation. Command: `cargo test -p xtask missing_mapped_step_fails`.
- `gate_parity_real_tree`: `cargo xtask lint-gate-parity` prints
  `lint-gate-parity: OK (3 gates in parity)` and exits 0 on the real tree.
  Command: `cargo xtask lint-gate-parity`.
- `gates_lanes_script_still_parses`: `bash scripts/gates-lanes-test.sh` exits 0.

**Acceptance:**
- `cargo test -p xtask` passes.
- `cargo xtask lint-gate-parity` exits 0 with 3 gates.
- `cargo fmt --check --all` and `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `bash scripts/gates-local.sh` picks up `lint-doc-links` from the registry
  (visible in `GATES_ONLY=lint-doc-links bash scripts/gates-local.sh`).

- [x] 3.1
