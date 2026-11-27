# Tasks: allow-deprecated-ratchet

Single-phase change. Twelve tasks in execution order. Tasks 3.2 to 3.8
close the findings of the holistic review rounds.

## Environment for every task

- `WT=/home/shared/rust-camel-worktrees/allow-deprecated-ratchet` is the
  worktree. Run every command there. Do not build in
  `/home/kenny/dev/rust-camel`.
- `EV=/home/shared/tmp/allow-deprecated-ratchet/evidence` holds evidence
  files. Create it with `mkdir -p`. It is outside the worktree.
- Before any cargo command:

  ```
  export CARGO_TARGET_DIR=/home/shared/tmp/allow-deprecated-ratchet/target
  export TMPDIR=/home/shared/tmp/allow-deprecated-ratchet/tmp
  mkdir -p "$TMPDIR"
  ```

- Git: use `git -C "$WT"`. Do not run `git push`, `git switch`, or `git
  stash`.
- Precondition: `git -C "$WT" status --short` is empty before task 1.1. The
  conductor commits the plan artifacts first.
- From the task 1.2 commit to the task 2.1 commit, `cargo xtask
  lint-no-deprecated` exits 1 on the worktree with 4 violations. That state
  is expected.
- Commit messages follow the `## COMMIT CONVENTION` of `AGENTS.md` and
  reference `Bd: rc-efo1d`.
- Each new function outside `mod tests` has a `///` doc comment, as the other
  items of the file have.
- No new `#[allow(deprecated)]` in any file under `crates/` or `bridges/`.
  Test snippets in `lint_no_deprecated.rs` are string literals. They are the
  only permitted occurrences.
- Test style in `lint_no_deprecated.rs`: each test function has a `///` doc
  comment. Use `.expect("reason")`, never `unwrap()`.
- Spec: `openspec/changes/allow-deprecated-ratchet/specs/allow-deprecated-ratchet/spec.md`.
  Design: `openspec/changes/allow-deprecated-ratchet/design.md`.
- Test command for each named test:
  `cargo test -p xtask lint_no_deprecated::tests::` with the test name
  appended.

## lint_no_deprecated.rs: suppression rule

### Task 1.1: Reproduce the defect as a failing test (red commit)

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified, `#[cfg(test)] mod tests` only)

**Steps:**
1. In `mod tests`, delete the test `allow_deprecated_passes`.
2. Add the test `unmarked_allow_deprecated_is_flagged` with this body:

   ```rust
   let src = "pub fn a() {}\n#[allow(deprecated)]\npub fn b() {}\n";
   let v = lint_no_deprecated_src(src, "synthetic.rs").expect("snippet parses");
   assert_eq!(v.len(), 1, "unmarked allow(deprecated) must be flagged: {v:?}");
   assert_eq!(v[0].file, "synthetic.rs", "file must be reported: {v:?}");
   assert_eq!(v[0].line, 2, "attribute is on line 2: {v:?}");
   assert!(
       v[0].snippet.contains("// allow-deprecated: <reason>"),
       "snippet must show the marker format: {:?}",
       v[0].snippet
   );
   ```

3. Run `cargo test -p xtask lint_no_deprecated::tests`. Exactly one test
   fails, with the message `unmarked allow(deprecated) must be flagged: []`.
   That is the defect: the lint lets an unmarked suppression pass today.
4. Commit the failing test, and only that file.

**Tests:**
- `unmarked_allow_deprecated_is_flagged`
  - setup: `src = "pub fn a() {}\n#[allow(deprecated)]\npub fn b() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: one violation, file `synthetic.rs`, line 2, snippet contains
    `// allow-deprecated: <reason>`
  - expected: FAIL in this task. It passes after task 1.2.

**Acceptance:**
- `grep -c 'fn allow_deprecated_passes' scripts/xtask/src/lint_no_deprecated.rs`
  prints 0.
- `cargo test -p xtask lint_no_deprecated::tests` exits non-zero and reports
  exactly one failure, `unmarked_allow_deprecated_is_flagged`.
- `git -C "$WT" status --short` is empty after the commit.

- [x] 1.1

### Task 1.2: Flag unmarked suppressions and honor the marker

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)
- `scripts/xtask/src/main.rs` (modified, one string literal)
- `$EV/task-1.2-real-sites.txt` (evidence, not committed)

**Steps:**
1. Write the six new tests of the Tests block first. Run them. Four fail
   today: `empty_reason_does_not_suppress`,
   `cfg_attr_unmarked_allow_deprecated_is_flagged`,
   `expect_deprecated_is_flagged`, and `marker_marks_one_suppression`. The
   test `unmarked_allow_deprecated_is_flagged` from task 1.1 fails too.
2. Add these items to `lint_no_deprecated.rs`, above the visitor:

   ```rust
   /// Inline marker that adjudicates one `allow(deprecated)` suppression.
   pub const ALLOW_MARKER: &str = "// allow-deprecated:";

   /// Suffix that a suppression violation appends to its source line, so each
   /// reported line shows the required marker format.
   const REMEDY: &str =
       "[needs // allow-deprecated: <reason> on or directly above the attribute]";
   ```

3. Add `fn nested_meta(meta: &syn::Meta) -> Option<Vec<syn::Meta>>`. It returns
   the comma-separated `Meta` items inside a list attribute. It returns `None`
   when `meta` is not `syn::Meta::List` or when the tokens do not parse as
   `Punctuated::<syn::Meta, Token![,]>`. Parse with `syn::parse::Parser`, the
   same way `cfg_attr_has_deprecated` does. Do not change
   `cfg_attr_has_deprecated`.
4. Add `fn meta_suppresses_deprecated(meta: &syn::Meta) -> bool`. It is true
   when the path of `meta` is `allow` or `expect` and one nested `Meta` has
   the path `deprecated`. Use `is_ident`, so `clippy::deprecated` is not a
   match.
5. Add `fn is_suppression(attr: &syn::Attribute) -> bool`. It is true when:
   - the path of `attr` is `allow` or `expect` and one nested `Meta` has the
     path `deprecated`, or
   - the path of `attr` is `cfg_attr` and one nested `Meta` after the first
     satisfies `meta_suppresses_deprecated`.

   Inner attributes (`#![allow(deprecated)]`) take the same rule, because
   `syn::visit` reports them through `visit_attribute`.
6. Add `fn marker_is_valid(text: &str) -> bool`, the same rule as
   `marker_is_valid` in `lint_no_free_port.rs`: `text.find(ALLOW_MARKER)`
   finds the marker and the text after the marker is not whitespace.
7. Add `fn marker_line(lines: &[&str], line: usize) -> Option<usize>`. `line`
   is 1-based. The function returns:
   - `Some(line)` when `lines[line - 1]` satisfies `marker_is_valid`;
   - else `Some(line - 1)` when `line >= 2` and the text `lines[line - 2]`,
     with leading whitespace removed, starts with `ALLOW_MARKER` and satisfies
     `marker_is_valid`;
   - else `None`.

   The second rule makes a doc comment (`///`) no marker. It also makes a
   marker that trails a different attribute line no marker for the next line.
8. Change `DeprecatedVisitor`. Add the field `marked: usize`. Add the field
   `used_markers: std::collections::BTreeSet<usize>`. In
   `visit_attribute`, keep the declaration rule and its `Violation` as they
   are. Then, for an attribute that is not a declaration and satisfies
   `is_suppression`:
   - `marker_line` returns `Some(marker)` and `used_markers.insert(marker)`
     returns true: add 1 to `marked`.
   - any other result: push a `Violation` with the file and the attribute
     line. The snippet is the trimmed source line, then one space, then
     `REMEDY`.

   Read the result of `marker_line` into a local before you call `insert`.
9. Add `fn scan_src(src: &str, file_path: &str) -> Result<(Vec<Violation>, usize), String>`
   with the body of the `lint_no_deprecated_src` of today. It returns the
   violations and `marked`. Change `lint_no_deprecated_src` to return only the
   violations of `scan_src`. Its signature stays.
10. In `lint_no_deprecated`, the walk calls `scan_src` and extends
    `violations` with the first element. It does not read the second element
    in this task. Task 3.1 reads it.
11. In `main.rs`, in the `Commands::LintNoDeprecated` arm, change the string
    literal `"DEPRECATED-ATTRIBUTE VIOLATIONS ({} found):"` to
    `"lint-no-deprecated VIOLATIONS ({} found):"`. Change nothing else in
    `main.rs`.
12. Run `cargo test -p xtask lint_no_deprecated::tests` until all tests pass.
13. Run `cargo fmt --check --all` and
    `cargo clippy -p xtask --all-targets -- -D warnings`. Fix what they
    report.
14. Run `cargo xtask lint-no-deprecated` in the worktree. It exits 1 and
    reports exactly 4 violations: the real sites in the table of
    `proposal.md`. Save the output and the exit code to
    `$EV/task-1.2-real-sites.txt`. If it reports a different count, STOP and
    report each extra `file:line`. Do not add a marker in this task.
15. Commit the two source files.

**Tests:** ("Before" is the result before step 2.)
- `marked_allow_deprecated_passes`
  - setup: `src = "// allow-deprecated: legacy re-export\n#[allow(deprecated)]\npub fn a() {}\n#[allow(deprecated)] // allow-deprecated: legacy test\npub fn b() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `assert!(v.is_empty(), "marked suppressions must pass: {v:?}")`
  - before: pass (guard)
- `unmarked_allow_deprecated_is_flagged` (from task 1.1)
  - assert: unchanged
  - before: FAIL. After step 12: pass.
- `empty_reason_does_not_suppress`
  - setup: `src = "#[allow(deprecated)] // allow-deprecated:\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` with the message
    `"empty reason must not suppress: {v:?}"`, and `v[0].line == 1`
  - before: FAIL
- `cfg_attr_marked_allow_deprecated_passes` (replaces
  `cfg_attr_allow_deprecated_passes`: delete the old test)
  - setup: `src = "// allow-deprecated: cfg-gated legacy call\n#[cfg_attr(feature = \"x\", allow(deprecated))]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `assert!(v.is_empty(), "marked cfg_attr allow(deprecated) must pass: {v:?}")`
  - before: pass (guard)
- `cfg_attr_unmarked_allow_deprecated_is_flagged`
  - setup: `src = "#[cfg_attr(feature = \"x\", allow(deprecated))]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` with the message
    `"unmarked cfg_attr allow(deprecated) must be flagged: {v:?}"`, and
    `v[0].line == 1`
  - before: FAIL
- `expect_deprecated_is_flagged`
  - setup: `src = "#[expect(deprecated)]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` with the message
    `"unmarked expect(deprecated) must be flagged: {v:?}"`, and `v[0].line == 1`
  - before: FAIL
- `marker_marks_one_suppression` (two arrangements in one test)
  - setup (a): `src = "// allow-deprecated: first\n#[allow(deprecated)]\n#[allow(deprecated)]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"a marker above marks only the next suppression: {v:?}"`, and
    `v[0].line == 3`
  - setup (b): `src = "// allow-deprecated: first\n#[allow(deprecated)] #[cfg_attr(feature = \"x\", allow(deprecated))]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): `v.len() == 1` with the message
    `"one marker line does not mark two suppressions: {v:?}"`, and
    `v[0].line == 2`
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask lint_no_deprecated::tests` exits 0.
- `grep -c 'fn cfg_attr_allow_deprecated_passes' scripts/xtask/src/lint_no_deprecated.rs`
  prints 0.
- `cfg_attr_has_deprecated`, `lint_no_deprecated_src`, and the four
  declaration tests `deprecated_bare_is_flagged`,
  `deprecated_with_args_is_flagged`, `cfg_attr_bare_deprecated_is_flagged`,
  and `cfg_attr_deprecated_with_args_is_flagged` pass without an edit.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 1 with 4 violations.
  The output is in `$EV/task-1.2-real-sites.txt`.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs` and
  `scripts/xtask/src/main.rs`.

- [x] 1.2

### Task 1.3: Guard the declaration rule and describe the suppression rule

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Add the test `deprecated_declaration_still_flagged` from the Tests block.
   Run it. It passes today. It must pass after each later task.
2. Replace the module doc comment (the `//!` lines at the top of the file)
   with this text:

   ```rust
   //! Enforce ADR-0090: the pre-1.0 policy is delete, not hide. No
   //! `#[deprecated]` attribute, bare or nested in `#[cfg_attr(.., deprecated)]`,
   //! may appear anywhere in workspace Rust sources. Test files are in
   //! scope: a hidden API is a hidden API regardless of where it is declared.
   //!
   //! The same rule covers the other half of the policy: silencing a
   //! deprecation warning in place of removing the deprecated call. An
   //! `#[allow(deprecated)]` or `#[expect(deprecated)]` attribute (including
   //! `#[cfg_attr(.., allow(deprecated))]` forms) is a suppression. A
   //! suppression is a violation unless it carries the inline marker
   //! `// allow-deprecated: <reason>` with a non-empty reason on the first
   //! source line of the attribute, or on the comment-only line directly
   //! above it. One marker line belongs to one suppression. A marker never
   //! suppresses a declaration.
   //!
   //! The scan is a `syn` AST walk. A declaration counts only when its path
   //! is exactly `deprecated`, or when a `cfg_attr` carries `deprecated` as a
   //! top-level nested attribute (an item after the first comma). Mentions in
   //! comments, doc prose, and string literals are not attribute paths and
   //! therefore never match.
   ```

3. Run `cargo test -p xtask lint_no_deprecated::tests`,
   `cargo fmt --check --all`, and
   `cargo clippy -p xtask --all-targets -- -D warnings`.
4. Commit the file.

**Tests:**
- `deprecated_declaration_still_flagged`
  - setup: `src = "pub fn a() {}\n// allow-deprecated: keep\n#[deprecated]\npub fn b() {}\n#[deprecated(since = \"0.1.0\")]\npub fn c() {}\n#[cfg_attr(feature = \"x\", deprecated)]\npub fn d() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert:
    ```rust
    let lines: Vec<usize> = v.iter().map(|x| x.line).collect();
    assert_eq!(
        lines,
        vec![3, 5, 7],
        "three declaration forms on their own lines; a marker does not suppress a declaration: {v:?}"
    );
    ```
  - before: pass (guard)

**Acceptance:**
- `cargo test -p xtask lint_no_deprecated::tests` exits 0.
- `grep -c 'and .#\[allow(deprecated)\]. are not' scripts/xtask/src/lint_no_deprecated.rs`
  prints 0. (The old doc said that `#[allow(deprecated)]` never matches.)
- `grep -c 'allow-deprecated: <reason>' scripts/xtask/src/lint_no_deprecated.rs`
  prints 2 or more. (The new doc and `REMEDY` state the marker.)
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs`.

- [x] 1.3

## Seeded suppression sites

### Task 2.1: Mark the four existing suppressions

**Files:**
- `crates/camel-processor/src/lib.rs` (modified, one comment line)
- `crates/camel-test/src/harness.rs` (modified, two comment lines)
- `crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs` (modified, one comment line)

**Steps:**
1. In `crates/camel-processor/src/lib.rs`, insert one line directly above the
   line `#[allow(deprecated)]` that precedes `pub use error_handler::{`. That
   line is line 87 in the worktree, below `#[rustfmt::skip]`. The new line
   has no indentation:

   ```
   // allow-deprecated: pub use of error_handler items; seeded suppression, audit in rc-rgajy
   ```

2. In `crates/camel-test/src/harness.rs`, insert one line directly above each
   of the two lines `    #[allow(deprecated)]`. The new lines have four spaces
   of indentation, the same as the attribute. The attributes are lines 467
   and 511 in the worktree.
   - Above the one that precedes
     `async fn tst006_error_handler_invoked_on_failure`:

     ```
         // allow-deprecated: tst006 uses ExceptionPolicy; seeded suppression, audit in rc-rgajy
     ```

   - Above the one that precedes
     `async fn tst007_dead_letter_channel_receives_failed_exchange`:

     ```
         // allow-deprecated: tst007 uses ErrorHandlerService; seeded suppression, audit in rc-rgajy
     ```

3. In `crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs`,
   insert one line directly above the line `#[allow(deprecated)]` that
   precedes `async fn resources_subscribe_declines`. That line is line 278 in
   the worktree. The new line has no indentation:

   ```
   // allow-deprecated: calls the deprecated rmcp subscribe method on purpose to prove the decline
   ```

4. Change nothing else in the three files. No attribute, import, or code line
   changes. The diff adds four lines and removes none.
5. Run `cargo fmt --check --all`. The comment line between `#[rustfmt::skip]`
   and `#[allow(deprecated)]` must not change the formatted output.
6. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
   `lint-no-deprecated: OK (no violations)` and exits 0.
7. Commit the three files.

**Tests:**
- `cargo fmt --check --all`: exit 0.
- `cargo xtask lint-no-deprecated`: exit 0, output
  `lint-no-deprecated: OK (no violations)`.
- `MB=$(git -C "$WT" merge-base HEAD main)` then
  `git -C "$WT" diff --numstat "$MB" -- crates` prints exactly these three
  lines:

  ```
  1 0 crates/camel-processor/src/lib.rs
  2 0 crates/camel-test/src/harness.rs
  1 0 crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs
  ```

- `grep -rnE 'allow\(deprecated\)' crates --include='*.rs' | wc -l` prints 4.
- `grep -rnE '// allow-deprecated:' crates --include='*.rs' | wc -l` prints 4.

**Acceptance:**
- The four marker lines exist with the exact text of steps 1 to 3. Each one
  sits directly above its `#[allow(deprecated)]` line.
- The diff against the merge base with `main` for the three files is four
  added comment lines and no removed line.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-no-deprecated` exits 0.
- The commit changes only the three files.

- [x] 2.1

## lint_no_deprecated.rs: exact-count ratchet

### Task 3.1: Fail on a marked count that differs from the ratchet value

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)
- `scripts/xtask/src/main.rs` (modified, one doc comment)
- `scripts/xtask/ratchet-allow-deprecated.max` (new)
- `$EV/probe-p1-unmarked-fifth.txt`, `$EV/probe-p2-five-marked.txt`,
  `$EV/probe-p3-three-marked.txt`, `$EV/probe-p4-four-marked.txt` (evidence,
  not committed)

**Steps:**
1. Add `RATCHET_FILE` of step 2, the three helpers, and the six tests of the
   Tests block. Run the tests. Four fail today:
   `ratchet_exceeded_fails_naming_ratchet_file`,
   `ratchet_stale_fails_naming_ratchet_file`, `missing_ratchet_file_is_error`,
   and `malformed_ratchet_file_is_error`.
2. Add the constant below `REMEDY`:

   ```rust
   /// Name of the ratchet file inside `scripts/xtask/`.
   pub const RATCHET_FILE: &str = "ratchet-allow-deprecated.max";
   ```

3. Add `fn read_ratchet_max(path: &Path) -> Result<usize, String>` with the
   rule of `read_ratchet_max` in `lint_test_sleep.rs`:
   - read the file. On an error, return `cannot read {path}: {e}`, where
     `{path}` is `path.display()`;
   - take the first trimmed line that is not empty and does not start with
     `#`. Parse it as `usize`;
   - when no such line parses, return `{path} must contain one integer line`.

   Unlike the function in `lint_test_sleep.rs`, `path` is the full path of
   the ratchet file. Do not join `scripts/xtask/RATCHET_FILE` inside this
   function. `check_ratchet` builds that path.
4. Add `fn check_ratchet(marked: usize, workspace_root: &Path) -> Result<(), String>`.
   Let `path` be `workspace_root.join("scripts").join("xtask").join(RATCHET_FILE)`.
   Let `max` be `read_ratchet_max(&path)?`. The function returns:
   - `Ok(())` when `marked == max`;
   - `Err` with exactly
     `{path}: suppressions: {marked}; ratchet value: {max}. Remove the new suppression (ADR-0090: delete, not hide), or raise the value in that file only under an approved bd issue.`
     when `marked > max`;
   - `Err` with exactly
     `{path}: suppressions: {marked}; ratchet value: {max}. Stale ratchet: shrink the file to {marked}.`
     when `marked < max`.

   `{path}` is `path.display()`. A test asserts on
   `suppressions: {n}; ratchet value: {m}`, so keep that part byte-exact.
5. In `lint_no_deprecated`, add `let mut marked = 0usize;` before the walk.
   Add the second element of each `scan_src` result to it. After the walk,
   before the final `Ok`:
   - when `violations` is not empty, return `Ok(violations)` at once;
   - else call `check_ratchet(marked, workspace_root)?`.

   The walk stays before the ratchet read. So `walk_error_is_error_not_ok`
   needs no change.
6. Create `scripts/xtask/ratchet-allow-deprecated.max` with exactly this
   content. The last line is `4`.

   ```
   # Exact-count ratchet for `cargo xtask lint-no-deprecated` (bd rc-efo1d,
   # mission 625). Same file shape as ratchet-test-sleep.max. Different rule:
   # the marked count must EQUAL the integer below.
   #
   # ADR-0090 policy: delete, do not hide. An `#[allow(deprecated)]` or
   # `#[expect(deprecated)]` suppression (including `cfg_attr` forms) is a
   # violation unless it carries `// allow-deprecated: <reason>` with a
   # non-empty reason on the attribute line or on the comment-only line
   # directly above it. Marked suppressions are counted here. Unmarked ones
   # fail with file and line.
   #
   # The integer below is the number of marked suppressions under crates/ and
   # bridges/. The lint fails when the count is ABOVE it: do not raise this
   # value to admit a new suppression without an approved bd issue that
   # records why the deprecated call cannot be removed. The lint also fails
   # when the count is BELOW it (stale ratchet): a removed suppression must
   # not leave slack for a silent new one.
   #
   # To lower it: delete a suppression and its marker, edit the number down
   # to the new count, drop the entry below, then run
   # `cargo xtask lint-no-deprecated` to confirm.
   #
   # Marked inventory at seed (2026-11-27). Documentation only: the lint
   # counts markers and does not read this list, so a moved site passes.
   # - crates/camel-processor/src/lib.rs: pub use of error_handler items
   #   (seeded suppression, audit in bd rc-rgajy)
   # - crates/camel-test/src/harness.rs: tst006_error_handler_invoked_on_failure
   #   (seeded suppression, audit in bd rc-rgajy)
   # - crates/camel-test/src/harness.rs: tst007_dead_letter_channel_receives_failed_exchange
   #   (seeded suppression, audit in bd rc-rgajy)
   # - crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs:
   #   resources_subscribe_declines calls the deprecated rmcp subscribe method
   #   on purpose to prove the decline
   4
   ```

7. Append this paragraph to the module doc comment of
   `lint_no_deprecated.rs`:

   ```rust
   //!
   //! Marked suppressions are counted against an exact-count ratchet in
   //! `scripts/xtask/ratchet-allow-deprecated.max`. A count above the value
   //! fails. A count below the value fails as stale. A missing or malformed
   //! ratchet file is an error. Per-site violations come first: the ratchet is
   //! read only when the scan reports no violation.
   ```

8. In `main.rs`, replace the doc comment of the `LintNoDeprecated` variant
   with:

   ```rust
       /// Enforce ADR-0090: the pre-1.0 policy is delete, not hide — no
       /// `#[deprecated]` attributes (including `#[cfg_attr(.., deprecated)]`
       /// forms) anywhere in workspace Rust sources. An `#[allow(deprecated)]`
       /// or `#[expect(deprecated)]` suppression (including `cfg_attr` forms)
       /// is a violation unless it carries a `// allow-deprecated: <reason>`
       /// marker on the attribute line or on the line directly above it. The
       /// marked count must equal the value in
       /// `scripts/xtask/ratchet-allow-deprecated.max` (a missing or malformed
       /// ratchet file is an error). Exits non-zero on
       /// violations.
       LintNoDeprecated,
   ```

9. Run `cargo test -p xtask` (the whole crate), `cargo fmt --check --all`,
   and `cargo clippy -p xtask --all-targets -- -D warnings`.
10. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
    `lint-no-deprecated: OK (no violations)` and exits 0.
11. Run the four probes of the Probes block with the built binary. Save each
    output with its exit code to the evidence file of the probe.
12. Commit the three repository files. The evidence files stay outside the
    worktree.

**Tests:** (helpers, then tests. "Before" is the result before step 3.)

Helpers in `mod tests`:

```rust
/// Write a ratchet file with the value `max` into a throwaway root.
fn seed_ratchet(root: &Path, max: usize) {
    let xtask = root.join("scripts").join("xtask");
    std::fs::create_dir_all(&xtask).expect("create scripts/xtask");
    std::fs::write(xtask.join(RATCHET_FILE), format!("# ratchet\n{max}\n"))
        .expect("write ratchet file");
}

/// Write `src` to the path `rel` under a throwaway root.
fn seed_source(root: &Path, rel: &str, src: &str) {
    let path = root.join(rel);
    let parent = path.parent().expect("rel has a parent directory");
    std::fs::create_dir_all(parent).expect("create source directory");
    std::fs::write(&path, src).expect("write source file");
}

/// `n` marked suppressions, one function each, three lines per function:
/// marker line, attribute line, function line.
fn marked_suppressions(n: usize) -> String {
    (0..n)
        .map(|i| {
            format!(
                "// allow-deprecated: seeded site {i}\n#[allow(deprecated)]\npub fn s{i}() {{}}\n"
            )
        })
        .collect()
}
```

The tests see `RATCHET_FILE` through the existing `use super::*;`.

- `ratchet_exceeded_fails_naming_ratchet_file`
  - setup: `let root = tempfile::tempdir().expect("temporary dir");`
    `seed_ratchet(root.path(), 4);`
    `seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(5));`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let err = lint_no_deprecated(root.path())
        .expect_err("5 marked suppressions over ratchet 4 must fail");
    assert!(err.contains(RATCHET_FILE), "error must name the ratchet file: {err}");
    assert!(
        err.contains("suppressions: 5; ratchet value: 4"),
        "error must name both numbers: {err}"
    );
    assert!(!err.contains("Stale ratchet"), "above the value is not stale: {err}");
    ```
  - before: FAIL
- `ratchet_stale_fails_naming_ratchet_file`
  - setup: tempdir, `seed_ratchet(root.path(), 4)`,
    `seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(3));`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let err = lint_no_deprecated(root.path())
        .expect_err("3 marked suppressions under ratchet 4 must fail as stale");
    assert!(err.contains(RATCHET_FILE), "error must name the ratchet file: {err}");
    assert!(
        err.contains("suppressions: 3; ratchet value: 4"),
        "error must name both numbers: {err}"
    );
    assert!(
        err.contains("shrink the file to 3"),
        "stale ratchet must say to shrink the file: {err}"
    );
    ```
  - before: FAIL
- `ratchet_equal_passes`
  - setup: tempdir, `seed_ratchet(root.path(), 4)`,
    `seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(4));`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let v = lint_no_deprecated(root.path())
        .expect("4 marked suppressions at ratchet 4 must pass");
    assert!(v.is_empty(), "equal count reports no violation: {v:?}");
    ```
  - before: pass (guard)
- `violations_reported_before_ratchet_mismatch`
  - setup: tempdir, `seed_ratchet(root.path(), 5)`,
    `seed_source(root.path(), "crates/x/src/a.rs", &format!("{}#[allow(deprecated)]\npub fn extra() {{}}\n", marked_suppressions(4)));`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let v = lint_no_deprecated(root.path())
        .expect("per-site violations win over a ratchet mismatch");
    assert_eq!(v.len(), 1, "the unmarked suppression is reported first: {v:?}");
    assert_eq!(v[0].line, 13, "the unmarked suppression is on line 13: {v:?}");
    ```
  - before: pass (guard)
- `missing_ratchet_file_is_error`
  - setup: tempdir with no ratchet file,
    `seed_source(root.path(), "crates/x/src/a.rs", "pub fn a() {}\n");`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let err = lint_no_deprecated(root.path())
        .expect_err("a missing ratchet file must fail, not pass");
    assert!(err.contains(RATCHET_FILE), "error must name the ratchet file: {err}");
    ```
  - before: FAIL
- `malformed_ratchet_file_is_error`
  - setup: tempdir. Run `std::fs::create_dir_all` on
    `root.path().join("scripts").join("xtask")`. Write `"# only comments\n"` to
    `xtask.join(RATCHET_FILE)`. Then
    `seed_source(root.path(), "crates/x/src/a.rs", "pub fn a() {}\n");`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let err = lint_no_deprecated(root.path())
        .expect_err("a ratchet file without an integer must fail");
    assert!(err.contains(RATCHET_FILE), "error must name the ratchet file: {err}");
    ```
  - before: FAIL

**Probes:** (end-to-end, with the binary that `cargo build -p xtask`
produces. The probes use throwaway roots `$EV/p1` to `$EV/p4`. They add no
file to the worktree. The `cd` is inside a subshell.)

```
BIN=/home/shared/tmp/allow-deprecated-ratchet/target/debug/xtask
cargo build -p xtask
probe_root() {  # $1 = root directory
  rm -rf "$1"
  mkdir -p "$1/bridges" "$1/scripts/xtask" "$1/crates/x/src"
  printf '[workspace]\n' > "$1/Cargo.toml"
  cp "$WT/scripts/xtask/ratchet-allow-deprecated.max" "$1/scripts/xtask/"
}
gen_marked() {  # $1 = number of marked suppressions, written to stdout
  for ((i = 0; i < $1; i++)); do
    printf '// allow-deprecated: seeded site %s\n#[allow(deprecated)]\npub fn s%s() {}\n' "$i" "$i"
  done
}
run_probe() {  # $1 = root directory, $2 = evidence file
  ( cd "$1" && "$BIN" lint-no-deprecated; echo "exit=$?" ) > "$2" 2>&1
}
```

Set `BIN`, then define the three functions and run each probe in one shell
call. A shell function does not survive to the next call. The `cd` is
inside a subshell.

- P1, `$EV/probe-p1-unmarked-fifth.txt`:

  ```
  probe_root "$EV/p1"
  { gen_marked 4; printf '#[allow(deprecated)]\npub fn fifth() {}\n'; } > "$EV/p1/crates/x/src/a.rs"
  run_probe "$EV/p1" "$EV/probe-p1-unmarked-fifth.txt"
  ```

  Expected output: the header
  `lint-no-deprecated VIOLATIONS (1 found):`, then the line
  `  crates/x/src/a.rs:13  #[allow(deprecated)] [needs // allow-deprecated: <reason> on or directly above the attribute]`,
  then one empty line (`main.rs` prints `\nlint-no-deprecated: FAILED`),
  then `lint-no-deprecated: FAILED`, then `exit=1`.
- P2, `$EV/probe-p2-five-marked.txt`:

  ```
  probe_root "$EV/p2"
  gen_marked 5 > "$EV/p2/crates/x/src/a.rs"
  run_probe "$EV/p2" "$EV/probe-p2-five-marked.txt"
  ```

  Expected output:
  `lint-no-deprecated error: $EV/p2/scripts/xtask/ratchet-allow-deprecated.max: suppressions: 5; ratchet value: 4. Remove the new suppression (ADR-0090: delete, not hide), or raise the value in that file only under an approved bd issue.`,
  then `exit=1`.
- P3, `$EV/probe-p3-three-marked.txt`:

  ```
  probe_root "$EV/p3"
  gen_marked 3 > "$EV/p3/crates/x/src/a.rs"
  run_probe "$EV/p3" "$EV/probe-p3-three-marked.txt"
  ```

  Expected output:
  `lint-no-deprecated error: $EV/p3/scripts/xtask/ratchet-allow-deprecated.max: suppressions: 3; ratchet value: 4. Stale ratchet: shrink the file to 3.`,
  then `exit=1`.
- P4, `$EV/probe-p4-four-marked.txt`:

  ```
  probe_root "$EV/p4"
  gen_marked 4 > "$EV/p4/crates/x/src/a.rs"
  run_probe "$EV/p4" "$EV/probe-p4-four-marked.txt"
  ```

  Expected output: `lint-no-deprecated: OK (no violations)`, then `exit=0`.

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- The four probe files exist. Each one holds its expected output and exit
  code.
- `git -C "$WT" status --short` is empty after the commit.
- `tail -1 scripts/xtask/ratchet-allow-deprecated.max` prints `4`.

- [x] 3.1

## lint_no_deprecated.rs: holistic review fixes

### Task 3.2: Close the four blocking findings of the holistic review

The holistic review (`reviewers/r_gpt`) rejected the first complete
implementation with four blocking findings and one doc finding. This task
closes all five. The spec and the design were amended for them.

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)
- `scripts/xtask/src/main.rs` (modified, the doc comment of `LintNoDeprecated` only)
- `scripts/xtask/ratchet-allow-deprecated.max` (modified, comment lines only; the last line stays `4`)
- `$EV/probe-p1-unmarked-fifth.txt`, `$EV/probe-p2-five-marked.txt`,
  `$EV/probe-p3-three-marked.txt`, `$EV/probe-p4-four-marked.txt` (evidence,
  overwritten, not committed)

**Steps:**
1. Write the four new tests of the Tests block first. Run them. All four
   fail today.
2. Add two imports at the top of `lint_no_deprecated.rs`, next to
   `use crate::Violation;`. One module per `use` statement:

   ```rust
   use crate::scan_state::ScanState;
   use crate::scan_state::scan_line;
   ```

   If `cargo fmt --all` wants another order inside the group, let it.
3. Add the three functions below above the visitor.

   ```rust
   /// Scanner state at the start of each source line. Element `i` is the
   /// state before 0-based line `i`, so a line inside a block comment or a
   /// multi-line string literal does not start in `Normal`.
   fn line_start_states(lines: &[&str]) -> Vec<ScanState> {
       let mut states = Vec::with_capacity(lines.len() + 1);
       let mut state = ScanState::Normal;
       states.push(state);
       for line in lines {
           scan_line(line, &mut state, &mut |_| {});
           states.push(state);
       }
       states
   }

   /// Byte offset of the line comment that opens on this line in code
   /// context, given the scanner state at the start of the line. `None` when
   /// the line opens no line comment: it is code only, or it lies inside a
   /// block comment or a string literal.
   fn line_comment_start(text: &str, start: ScanState) -> Option<usize> {
       let mut from = 0;
       while let Some(offset) = text[from..].find("//") {
           let idx = from + offset;
           let mut state = start;
           scan_line(&text[..idx], &mut state, &mut |_| {});
           if state == ScanState::Normal {
               return Some(idx);
           }
           from = idx + 2;
       }
       None
   }

   /// True when the line comment at byte offset `idx` is a marker with a
   /// non-empty reason.
   fn marker_at(text: &str, idx: usize) -> bool {
       text[idx..].starts_with(ALLOW_MARKER)
           && !text[idx + ALLOW_MARKER.len()..].trim().is_empty()
   }
   ```

4. Delete `marker_is_valid` and `marker_line`. Add these two functions in
   their place:

   ```rust
   /// Marker line when the attribute's own source line carries a valid
   /// marker. `line` is 1-based.
   fn own_marker(lines: &[&str], starts: &[ScanState], line: usize) -> Option<usize> {
       let text = lines.get(line.checked_sub(1)?)?;
       let idx = line_comment_start(text, *starts.get(line - 1)?)?;
       marker_at(text, idx).then_some(line)
   }

   /// Marker line when the comment-only line directly above the attribute
   /// carries a valid marker.
   fn above_marker(lines: &[&str], starts: &[ScanState], line: usize) -> Option<usize> {
       if line < 2 {
           return None;
       }
       let text = lines.get(line - 2)?;
       let idx = line_comment_start(text, *starts.get(line - 2)?)?;
       (text[..idx].trim().is_empty() && marker_at(text, idx)).then_some(line - 1)
   }
   ```

   `starts` holds the start state of each 0-based line, so `starts[line - 1]`
   is the state before 1-based line `line`.
5. Change `DeprecatedVisitor`. Add the field `starts: Vec<ScanState>`. In
   `scan_src`, set it to `line_start_states(&lines)`. In `visit_attribute`:
   - The declaration rule stays as it is: an `if` that pushes the declaration
     `Violation`.
   - The suppression rule becomes a second, independent
     `if is_suppression(attr)` block. It does not start with `else`. Its body
     selects the first free candidate, the own-line candidate first:

     ```rust
     let line = attr.span().start().line;
     let candidates = [
         own_marker(&self.lines, &self.starts, line),
         above_marker(&self.lines, &self.starts, line),
     ];
     let free = candidates
         .into_iter()
         .flatten()
         .find(|marker| !self.used_markers.contains(marker));
     match free {
         Some(marker) => {
             self.used_markers.insert(marker);
             self.marked += 1;
         }
         None => {
             // The violation push of task 1.2, unchanged: file, line, and
             // the snippet `<trimmed source line> <REMEDY>`.
         }
     }
     ```

     Keep the doc comments of the visitor and of the field `used_markers`
     accurate.
6. Change `read_ratchet_max` to this body. Its doc comment states the three
   error cases.

   ```rust
   let content = std::fs::read_to_string(path)
       .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
   let one_line = || format!("{} must contain one integer line", path.display());
   let mut data_lines = content
       .lines()
       .map(str::trim)
       .filter(|l| !l.is_empty() && !l.starts_with('#'));
   let max = data_lines
       .next()
       .and_then(|l| l.parse::<usize>().ok())
       .ok_or_else(|| one_line())?;
   if data_lines.next().is_some() {
       return Err(one_line());
   }
   Ok(max)
   ```

   A data line is a trimmed line that is not empty and does not start with
   `#`.
7. In `mod tests`, add the helper `seed_ratchet_text` below. Change
   `seed_ratchet` to call it.

   ```rust
   /// Write `text` as the ratchet file of a throwaway root.
   fn seed_ratchet_text(root: &Path, text: &str) {
       let xtask = root.join("scripts").join("xtask");
       std::fs::create_dir_all(&xtask).expect("create scripts/xtask");
       std::fs::write(xtask.join(RATCHET_FILE), text).expect("write ratchet file");
   }
   ```

8. Change `REMEDY` to exactly
   `[needs // allow-deprecated: <reason> on the attribute line or on the comment-only line directly above it]`.
   The tests assert on the substring `// allow-deprecated: <reason>`, which
   stays.
9. Replace the whole `//!` module doc comment with:

   ```rust
   //! Enforce ADR-0090: the pre-1.0 policy is delete, not hide. No
   //! `#[deprecated]` attribute, bare or nested in `#[cfg_attr(.., deprecated)]`,
   //! may appear anywhere in workspace Rust sources. Test files are in
   //! scope: a hidden API is a hidden API regardless of where it is declared.
   //!
   //! The same rule covers the other half of the policy: silencing a
   //! deprecation warning in place of removing the deprecated call. An
   //! `#[allow(deprecated)]` or `#[expect(deprecated)]` attribute (including
   //! `#[cfg_attr(.., allow(deprecated))]` forms) is a suppression. A
   //! suppression is a violation unless it carries the inline marker
   //! `// allow-deprecated: <reason>` with a non-empty reason on the first
   //! source line of the attribute, or on the comment-only line directly
   //! above it. The marker must be a line comment in code context: marker text
   //! inside a string literal or a block comment is not a marker. One marker
   //! line belongs to one suppression. A suppression takes the marker on its
   //! own line first. The declaration check and the suppression check run
   //! independently. A marker never suppresses a declaration.
   //!
   //! The scan is a `syn` AST walk. A declaration counts only when its path
   //! is exactly `deprecated`, or when a `cfg_attr` carries `deprecated` as a
   //! top-level nested attribute (an item after the first comma). Mentions in
   //! comments, doc prose, and string literals are not attribute paths and
   //! therefore never match.
   //!
   //! Marked suppressions are counted against an exact-count ratchet in
   //! `scripts/xtask/ratchet-allow-deprecated.max`. A count above the value
   //! fails. A count below the value fails as stale. A missing or malformed
   //! ratchet file is an error. The file must hold one data line. Per-site
   //! violations come first: the ratchet is read only when the scan reports
   //! no violation.
   ```

10. In `main.rs`, replace the doc comment of `LintNoDeprecated` with:

    ```rust
        /// Enforce ADR-0090: the pre-1.0 policy is delete, not hide — no
        /// `#[deprecated]` attributes (including `#[cfg_attr(.., deprecated)]`
        /// forms) anywhere in workspace Rust sources. An `#[allow(deprecated)]`
        /// or `#[expect(deprecated)]` suppression (including `cfg_attr` forms)
        /// is a violation unless a line comment `// allow-deprecated: <reason>`
        /// with a non-empty reason sits on the attribute's first source line or
        /// on the comment-only line directly above it. One marker line belongs
        /// to one suppression. The marked count must equal the value in
        /// `scripts/xtask/ratchet-allow-deprecated.max` (a missing or malformed
        /// ratchet file is an error). Exits non-zero on violations.
        LintNoDeprecated,
    ```

11. In `scripts/xtask/ratchet-allow-deprecated.max`, replace two comment
    paragraphs. The last line stays `4`.
    - Replace the paragraph that starts `# ADR-0090 policy: delete, do not hide.`
      with:

      ```
      # ADR-0090 policy: delete, do not hide. An `#[allow(deprecated)]` or
      # `#[expect(deprecated)]` suppression (including `cfg_attr` forms) is a
      # violation unless a line comment `// allow-deprecated: <reason>` with a
      # non-empty reason sits on the attribute's first source line or on the
      # comment-only line directly above it. One marker line belongs to one
      # suppression. Marked suppressions are counted here. Unmarked ones fail
      # with file and line.
      ```

    - Replace the paragraph that starts `# The integer below is the number of`
      with:

      ```
      # The integer below is the only data line of this file. It is the number of
      # marked suppressions under crates/ and bridges/. The lint fails when the
      # count is ABOVE it: do not raise this value to admit a new suppression
      # without an approved bd issue that records why the deprecated call cannot
      # be removed. The lint also fails when the count is BELOW it (stale
      # ratchet): a removed suppression must not leave slack for a silent new
      # one. A second data line is an error.
      ```

12. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
    tests of tasks 1.1 to 3.1 pass without an edit.
13. Run `cargo fmt --check --all` and
    `cargo clippy -p xtask --all-targets -- -D warnings`.
14. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
    `lint-no-deprecated: OK (no violations)` and exits 0.
15. Run the four probes of task 3.1 again with the functions of that task.
    Save each output to the same evidence file. Only the P1 violation line
    changes: its snippet ends with the new `REMEDY` text. P2, P3, and P4
    keep the output of task 3.1.
16. Commit the three repository files.

**Tests:** (command for each test:
`cargo test -p xtask lint_no_deprecated::tests::` with the test name
appended. "Before" is the result before step 2.)
- `marker_text_in_literal_or_block_comment_is_not_a_marker` (two
  arrangements in one test)
  - setup (a): `src = "#[expect(deprecated, reason = \"// allow-deprecated: fake\")]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"marker text inside a string literal is not a marker: {v:?}"`, and
    `v[0].line == 1`
  - setup (b): `src = "/*\n// allow-deprecated: fake\n*/\n#[allow(deprecated)]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): `v.len() == 1` with the message
    `"marker text inside a block comment is not a marker: {v:?}"`, and
    `v[0].line == 4`
  - before: FAIL
- `two_markers_mark_two_suppressions_on_one_line`
  - setup: `src = "// allow-deprecated: first\n#[allow(deprecated)] #[cfg_attr(feature = \"x\", allow(deprecated))] // allow-deprecated: second\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `assert!(v.is_empty(), "two markers mark two suppressions on one line: {v:?}")`
  - before: FAIL
- `cfg_attr_declaration_and_suppression_report_both`
  - setup: `src = "#[cfg_attr(unix, deprecated, allow(deprecated))]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert:
    ```rust
    assert_eq!(v.len(), 2, "a declaration and a suppression report both: {v:?}");
    assert_eq!(v[0].line, 1, "declaration is on line 1: {v:?}");
    assert_eq!(v[1].line, 1, "suppression is on line 1: {v:?}");
    assert_eq!(v[0].snippet, "#[cfg_attr(unix, deprecated, allow(deprecated))]");
    assert!(v[1].snippet.contains("needs // allow-deprecated"), "{v:?}");
    ```
  - before: FAIL
- `ratchet_file_with_extra_data_is_error` (two arrangements in one test)
  - setup (a): tempdir, `seed_ratchet_text(root.path(), "# ratchet\n4\n5\n")`,
    `seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(4))`
  - action (a): `lint_no_deprecated(root.path())`
  - assert (a):
    ```rust
    let err = lint_no_deprecated(root.path())
        .expect_err("two data lines in the ratchet file must fail");
    assert!(err.contains(RATCHET_FILE), "error must name the ratchet file: {err}");
    assert!(err.contains("must contain one integer line"), "{err}");
    ```
  - setup (b): a second tempdir, `seed_ratchet_text(root.path(), "# ratchet\n4\nlowered by hand\n")`,
    `seed_source(root.path(), "crates/x/src/a.rs", &marked_suppressions(4))`
  - action (b): `lint_no_deprecated(root.path())`
  - assert (b): the same two asserts
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `grep -c 'fn marker_is_valid\|fn marker_line' scripts/xtask/src/lint_no_deprecated.rs`
  prints 0.
- `tail -1 scripts/xtask/ratchet-allow-deprecated.max` prints `4`.
- The four probe files hold the output of this run. The P1 violation line
  ends with the new `REMEDY` text.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only the three repository files.

- [x] 3.2

### Task 3.3: Close the second holistic review round

The second holistic review (`reviewers/r_gpt`) rejected with two blocking
findings and one doc finding. This task closes the two blocking findings
that can produce a wrong result and the doc finding. It documents the third
case as a scanner limitation with its own bd issue.

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)
- `scripts/xtask/src/main.rs` (modified, the doc comment of `LintNoDeprecated` only)
- `scripts/xtask/ratchet-allow-deprecated.max` (modified, comment lines only; the last line stays `4`)
- `$EV/probe-p1-unmarked-fifth.txt` (evidence, overwritten, not committed).
  P2, P3, and P4 keep their output.

**Steps:**
1. Write the four new tests of the Tests block first. Run them. All four
   fail today.
2. Add two imports next to `use crate::Violation;`. One module per `use`
   statement:

   ```rust
   use proc_macro2::TokenStream;
   use proc_macro2::TokenTree;
   ```

   If `cargo fmt --all` wants another order inside the group, let it.
3. Add this function above `cfg_attr_has_deprecated`:

   ```rust
   /// The attributes that a `cfg_attr` list carries after its condition.
   /// The condition is the first top-level comma segment. It can be any
   /// token sequence, for example the boolean literal `true`, which is not
   /// a `syn::Meta`. Returns `None` when `attr` is not a list or when a
   /// payload segment does not parse as `syn::Meta`.
   fn cfg_attr_payload(attr: &syn::Attribute) -> Option<Vec<syn::Meta>> {
       let syn::Meta::List(list) = &attr.meta else {
           return None;
       };
       let mut segments: Vec<TokenStream> = vec![TokenStream::new()];
       for tree in list.tokens.clone() {
           if let TokenTree::Punct(punct) = &tree
               && punct.as_char() == ','
           {
               segments.push(TokenStream::new());
           } else {
               segments
                   .last_mut()
                   .expect("segments starts with one element")
                   .extend(std::iter::once(tree));
           }
       }
       let mut metas = Vec::new();
       for segment in segments.into_iter().skip(1) {
           if segment.is_empty() {
               continue;
           }
           metas.push(syn::parse2::<syn::Meta>(segment).ok()?);
       }
       Some(metas)
   }
   ```

4. Change the body of `cfg_attr_has_deprecated` to:

   ```rust
   cfg_attr_payload(attr)
       .is_some_and(|metas| metas.iter().any(|meta| meta.path().is_ident("deprecated")))
   ```

   Add one sentence to its doc comment: `The condition can be any token
   sequence, a boolean literal included.` The visitor keeps its call
   `attr.path().is_ident("cfg_attr") && cfg_attr_has_deprecated(attr)`.
   This closes the same gap in the declaration rule.
5. In `is_suppression`, the `cfg_attr` branch uses `cfg_attr_payload(attr)`
   in place of `nested_meta(&attr.meta)` with `skip(1)`:

   ```rust
   cfg_attr_payload(attr)
       .is_some_and(|metas| metas.iter().any(meta_suppresses_deprecated))
   ```

   `nested_meta` stays. `meta_suppresses_deprecated` still uses it.
6. In `line_comment_start`, change `from = idx + 2;` to `from = idx + 1;`.
   A candidate that overlaps the end of a block comment (`*///`) must not
   hide the real comment start one position later. Append this paragraph to
   the doc comment of the function:

   ```rust
   /// Limitation: the shared scanner does not track nested block comments
   /// (bd rc-1vwdr). A line comment after the inner close of a nested block
   /// comment counts as code context.
   ```

7. Change `REMEDY` to exactly
   `[needs // allow-deprecated: <reason> on the attribute's first source line or on the comment-only line directly above it, with a non-empty reason; one marker line per suppression]`.
8. In `main.rs`, replace the doc comment of `LintNoDeprecated` with:

   ```rust
       /// Enforce ADR-0090: the pre-1.0 policy is delete, not hide — no
       /// `#[deprecated]` attributes (including `#[cfg_attr(.., deprecated)]`
       /// forms) anywhere in workspace Rust sources. An `#[allow(deprecated)]`
       /// or `#[expect(deprecated)]` suppression (including `cfg_attr` forms)
       /// is a violation unless a line comment `// allow-deprecated: <reason>`
       /// with a non-empty reason sits on the attribute's first source line or
       /// on the comment-only line directly above it. One marker line belongs
       /// to one suppression. A suppression takes the marker on its own line
       /// first. The marked count must equal the value in
       /// `scripts/xtask/ratchet-allow-deprecated.max` (a missing or malformed
       /// ratchet file is an error). Exits non-zero on violations.
       LintNoDeprecated,
   ```

9. In `scripts/xtask/ratchet-allow-deprecated.max`, replace the paragraph
   that starts `# ADR-0090 policy: delete, do not hide.` with:

   ```
   # ADR-0090 policy: delete, do not hide. An `#[allow(deprecated)]` or
   # `#[expect(deprecated)]` suppression (including `cfg_attr` forms) is a
   # violation unless a line comment `// allow-deprecated: <reason>` with a
   # non-empty reason sits on the attribute's first source line or on the
   # comment-only line directly above it. One marker line belongs to one
   # suppression. A suppression takes the marker on its own line first.
   # Marked suppressions are counted here. Unmarked ones fail with file and
   # line.
   ```

   The module doc comment of `lint_no_deprecated.rs` needs no change. It
   already states the own-line-first rule.
10. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
    tests of tasks 1.1 to 3.2 pass without an edit.
11. Run `cargo fmt --check --all` and
    `cargo clippy -p xtask --all-targets -- -D warnings`.
12. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
    `lint-no-deprecated: OK (no violations)` and exits 0.
13. Run the four probes again with the functions of task 3.1. Save each
    output to the same evidence file. Only the P1 violation line changes:
    its snippet ends with the new `REMEDY` text.
14. Commit the three repository files.

**Tests:** (command for each test:
`cargo test -p xtask lint_no_deprecated::tests::` with the test name
appended. "Before" is the result before step 2.)
- `cfg_attr_boolean_condition_is_flagged`
  - setup: `src = "#[cfg_attr(true, allow(deprecated))]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` with the message
    `"a boolean condition does not hide a suppression: {v:?}"`, and
    `v[0].line == 1`
  - before: FAIL
- `cfg_attr_boolean_condition_counts_when_marked`
  - setup: `src = "// allow-deprecated: legacy\n#[cfg_attr(false, allow(deprecated))]\npub fn a() {}\n"`
  - action: `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert:
    ```rust
    assert!(v.is_empty(), "a marked boolean-condition suppression passes: {v:?}");
    assert_eq!(marked, 1, "a marked boolean-condition suppression counts: marked {marked}");
    ```
  - before: FAIL
- `marker_after_block_comment_is_a_marker`
  - setup: `src = "#[allow(deprecated)] /*x*/// allow-deprecated: real\npub fn a() {}\n"`
  - action: `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert:
    ```rust
    assert!(v.is_empty(), "a marker directly after a block comment is a marker: {v:?}");
    assert_eq!(marked, 1, "the marker after a block comment counts: marked {marked}");
    ```
  - before: FAIL
- `cfg_attr_boolean_condition_declaration_is_flagged`
  - setup: `src = "#[cfg_attr(true, deprecated)]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` with the message
    `"a boolean condition does not hide a declaration: {v:?}"`, `v[0].line == 1`,
    and `!v[0].snippet.contains("needs //")` (a declaration carries no
    remedy)
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `grep -c 'from = idx + 1;' scripts/xtask/src/lint_no_deprecated.rs`
  prints 1.
- `tail -1 scripts/xtask/ratchet-allow-deprecated.max` prints `4`.
- The P1 evidence file holds the new run. Its violation line ends with the
  new `REMEDY` text. P2, P3, and P4 are unchanged.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only the three repository files.

- [x] 3.3

### Task 3.4: Close the third holistic review round

The third holistic review (`reviewers/r_gpt`) rejected with three soundness
findings. The conductor reproduced each one with the binary at `3cc11356d`
(evidence `probe-c1` to `probe-c4` under `$EV`). This task closes two of them:
raw identifiers and a `cfg_attr` nested in a `cfg_attr` payload. It states the
third, an attribute that a macro body spells, as an exclusion with a test and
its own bd issue (`rc-12g39`).

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)
- `$EV/probe-p1-unmarked-fifth.txt` (evidence, overwritten, not committed).
  P2, P3, and P4 keep their output.

**Steps:**
1. Write the five new tests of the Tests block first. Run them. Tests 1 to 4
   fail today. Test 5 passes today and must pass after the change (it guards
   the exclusion).
2. Add the import `use syn::ext::IdentExt;` next to the other `use syn::`
   line. If `cargo fmt --all` wants another order inside the group, let it.
3. Delete `cfg_attr_payload` (the function that takes an `&syn::Attribute`)
   and add the five functions below. `meta_suppresses_deprecated` exists
   already: replace its body and its doc comment with the text here.

   ```rust
   /// True when `path` is the single identifier `name`. A raw identifier
   /// (`r#name`) is the same identifier.
   fn path_is(path: &syn::Path, name: &str) -> bool {
       path.get_ident().is_some_and(|ident| ident.unraw() == name)
   }

   /// True when `meta` is the declaration `deprecated`, also with arguments.
   fn meta_declares_deprecated(meta: &syn::Meta) -> bool {
       path_is(meta.path(), "deprecated")
   }

   /// True when `meta` is `allow(..)` or `expect(..)` with a nested `deprecated`
   /// path, i.e. the attribute suppresses a deprecated use. Raw identifiers are
   /// the same identifiers.
   fn meta_suppresses_deprecated(meta: &syn::Meta) -> bool {
       if !(path_is(meta.path(), "allow") || path_is(meta.path(), "expect")) {
           return false;
       }
       nested_meta(meta)
           .is_some_and(|items| items.iter().any(|item| path_is(item.path(), "deprecated")))
   }

   /// The attributes that the `cfg_attr` list in `tokens` carries after its
   /// condition. The condition is the first top-level comma segment. It can be
   /// any token sequence, for example the boolean literal `true`, which is not
   /// a `syn::Meta`. Returns `None` when a payload segment does not parse as
   /// `syn::Meta`.
   fn cfg_attr_payload(tokens: &TokenStream) -> Option<Vec<syn::Meta>> {
       let mut segments: Vec<TokenStream> = vec![TokenStream::new()];
       for tree in tokens.clone() {
           if let TokenTree::Punct(punct) = &tree
               && punct.as_char() == ','
           {
               segments.push(TokenStream::new());
           } else {
               segments
                   .last_mut()
                   .expect("segments starts with one element")
                   .extend(std::iter::once(tree));
           }
       }
       let mut metas = Vec::new();
       for segment in segments.into_iter().skip(1) {
           if segment.is_empty() {
               continue;
           }
           metas.push(syn::parse2::<syn::Meta>(segment).ok()?);
       }
       Some(metas)
   }

   /// True when `leaf` holds for `meta`, or for one attribute that a
   /// `cfg_attr` list carries after its condition, at any nesting depth of
   /// `cfg_attr`.
   fn meta_matches(meta: &syn::Meta, leaf: fn(&syn::Meta) -> bool) -> bool {
       if leaf(meta) {
           return true;
       }
       let syn::Meta::List(list) = meta else {
           return false;
       };
       if !path_is(&list.path, "cfg_attr") {
           return false;
       }
       cfg_attr_payload(&list.tokens)
           .is_some_and(|payload| payload.iter().any(|item| meta_matches(item, leaf)))
   }
   ```

4. Change the body of `is_suppression` to
   `meta_matches(&attr.meta, meta_suppresses_deprecated)`. Its doc comment
   stays accurate: an `allow` or `expect` attribute that lists `deprecated`,
   or a `cfg_attr` that carries one after its condition, at any depth.
5. In `visit_attribute`, delete the two locals `bare` and `nested`. Replace
   the condition of the declaration `if` with
   `meta_matches(&attr.meta, meta_declares_deprecated)`, stored in a local
   `declared`. Delete the function `cfg_attr_has_deprecated`.
6. In the module doc comment, replace the sentence that starts
   `//! The scan is a `syn` AST walk. A declaration counts only when its path`
   and ends `(an item after the first comma).` with these lines:

   ```rust
   //! The scan is a `syn` AST walk. A declaration counts when its path is
   //! `deprecated`, or when a `cfg_attr` carries `deprecated` in its payload
   //! at any nesting depth. A raw identifier is the same identifier. An
   //! attribute that a macro body spells is out of scope (bd rc-12g39).
   ```

   The sentence after it (`Mentions in comments, doc prose, and string
   literals are not attribute paths and therefore never match.`) stays.
7. Change the end of `REMEDY`: replace `one marker line per suppression]`
   with `one marker line per suppression, the own-line marker first]`.
8. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
   tests of tasks 1.1 to 3.3 pass without an edit. The four original
   declaration tests pass without an edit.
9. Run `cargo fmt --check --all` and
   `cargo clippy -p xtask --all-targets -- -D warnings`.
10. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
    `lint-no-deprecated: OK (no violations)` and exits 0.
11. Run the four probes again with the functions of task 3.1. Save each
    output to the same evidence file. Only the P1 violation line changes:
    its snippet ends with the new `REMEDY` text.
12. Commit the one repository file.

**Tests:** (command for each test:
`cargo test -p xtask lint_no_deprecated::tests::` with the test name
appended. "Before" is the result before step 2.)
- `raw_identifier_suppressions_are_flagged` (two arrangements in one test)
  - setup (a): `src = "#[allow(r#deprecated)]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"a raw identifier does not hide a suppression: {v:?}"`, and
    `v[0].line == 1`
  - setup (b): `src = "#[r#allow(deprecated)]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): the same two asserts
  - before: FAIL
- `raw_identifier_declaration_is_flagged`
  - setup: `src = "#[r#deprecated]\npub fn a() {}\n"`
  - action: `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` with the message
    `"a raw identifier does not hide a declaration: {v:?}", and
    `v[0].snippet == "#[r#deprecated]"`
  - before: FAIL
- `raw_identifier_suppression_counts_when_marked`
  - setup: `src = "// allow-deprecated: legacy\n#[r#expect(deprecated)]\npub fn a() {}\n"`
  - action: `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert:
    ```rust
    assert!(v.is_empty(), "a marked raw identifier suppression passes: {v:?}");
    assert_eq!(marked, 1, "a marked raw identifier suppression counts: marked {marked}");
    ```
  - before: FAIL
- `nested_cfg_attr_forms_follow_the_same_rules` (three arrangements in one
  test)
  - setup (a): `src = "#[cfg_attr(all(), cfg_attr(all(), allow(deprecated)))]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"a nested cfg_attr does not hide a suppression: {v:?}"`, and
    `v[0].line == 1`
  - setup (b): `src = "#[cfg_attr(all(), cfg_attr(all(), deprecated))]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): `v.len() == 1` with the message
    `"a nested cfg_attr does not hide a declaration: {v:?}", and
    `v[0].snippet == "#[cfg_attr(all(), cfg_attr(all(), deprecated))]"`
  - setup (c): `src = "// allow-deprecated: legacy\n#[cfg_attr(all(), cfg_attr(all(), allow(deprecated)))]\npub fn a() {}\n"`
  - action (c): `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert (c):
    ```rust
    assert!(v.is_empty(), "a marked nested cfg_attr suppression passes: {v:?}");
    assert_eq!(marked, 1, "a marked nested cfg_attr suppression counts: marked {marked}");
    ```
  - before: FAIL
- `macro_body_attribute_is_out_of_scope`
  - setup: `src = "macro_rules! helper {\n    () => {\n        #[allow(deprecated)]\n        pub fn extra() {}\n    };\n}\n"`
  - action: `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert:
    ```rust
    assert!(v.is_empty(), "a macro body is out of scope (bd rc-12g39): {v:?}");
    assert_eq!(marked, 0, "a macro body adds no marked suppression: marked {marked}");
    ```
  - before: pass (guard of the exclusion)

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `grep -c 'fn cfg_attr_has_deprecated' scripts/xtask/src/lint_no_deprecated.rs`
  prints 0.
- `grep -c 'is_ident(' scripts/xtask/src/lint_no_deprecated.rs` prints 0
  outside `mod tests` (every identifier comparison goes through `path_is`).
- The P1 evidence file holds the new run. P2, P3, and P4 are unchanged.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs`.

- [x] 3.4

### Task 3.5: Close the fourth holistic review round

The fourth holistic review (`reviewers/r_gpt`) rejected with two blocking
findings. The conductor reproduced both with the binary at `6e8261438`
(evidence `$EV/verification-probes-round4.txt`). This task closes the first
one. The second one is a defect of the shared scanner (bd `rc-t8scv`): a
lifetime with a non-ASCII name confuses the scanner. That case makes a
suppression COUNT as marked (probe C9b), so the exact ratchet still fails on
any new suppression. It cannot produce a false pass.

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Write the new test of the Tests block first. Run it. Its four
   arrangements fail today.
2. Replace `cfg_attr_payload` with this function. The return type changes:
   it no longer returns an `Option`.

   ```rust
   /// The attributes that the `cfg_attr` list in `tokens` carries after its
   /// condition. The condition ends at the first top-level comma. The payload
   /// splits at a top-level comma that is not inside angle brackets, so a
   /// value such as `f::<u8, u16>()` stays in one segment. A segment that does
   /// not parse as `syn::Meta` is dropped. The other segments still count.
   fn cfg_attr_payload(tokens: &TokenStream) -> Vec<syn::Meta> {
       let mut trees = tokens.clone().into_iter();
       for tree in trees.by_ref() {
           if let TokenTree::Punct(punct) = &tree
               && punct.as_char() == ','
           {
               break;
           }
       }
       let mut segments: Vec<TokenStream> = vec![TokenStream::new()];
       let mut angle_depth = 0usize;
       for tree in trees {
           let is_separator = match &tree {
               TokenTree::Punct(punct) if punct.as_char() == '<' => {
                   angle_depth += 1;
                   false
               }
               TokenTree::Punct(punct) if punct.as_char() == '>' && angle_depth > 0 => {
                   angle_depth -= 1;
                   false
               }
               TokenTree::Punct(punct) if punct.as_char() == ',' && angle_depth == 0 => true,
               _ => false,
           };
           if is_separator {
               segments.push(TokenStream::new());
           } else {
               segments
                   .last_mut()
                   .expect("segments starts with one element")
                   .extend(std::iter::once(tree));
           }
       }
       segments
           .into_iter()
           .filter(|segment| !segment.is_empty())
           .filter_map(|segment| syn::parse2::<syn::Meta>(segment).ok())
           .collect()
   }
   ```

3. In `meta_matches`, replace the last statement with:

   ```rust
   cfg_attr_payload(&list.tokens)
       .iter()
       .any(|item| meta_matches(item, leaf))
   ```

4. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
   tests of tasks 1.1 to 3.4 pass without an edit.
5. Run `cargo fmt --check --all` and
   `cargo clippy -p xtask --all-targets -- -D warnings`.
6. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
   `lint-no-deprecated: OK (no violations)` and exits 0.
7. Commit the one repository file. The probe evidence does not change in
   this task: `REMEDY` and the error templates stay.

**Tests:** (command:
`cargo test -p xtask lint_no_deprecated::tests::cfg_attr_payload_with_angle_bracket_commas_follows_the_same_rules`.
"Before" is the result before step 2.)
- `cfg_attr_payload_with_angle_bracket_commas_follows_the_same_rules` (four
  arrangements in one test)
  - setup (a): `src = "#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"a payload segment with a comma inside angle brackets does not hide a suppression: {v:?}"`
  - setup (b): `src = "#[cfg_attr(any(), doc = f::<u8, u16>(), allow(deprecated))]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): `v.len() == 1` with the message
    `"a suppression after such a segment is flagged: {v:?}"`
  - setup (c): `src = "// allow-deprecated: legacy\n#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]\npub fn a() {}\n"`
  - action (c): `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert (c):
    ```rust
    assert!(v.is_empty(), "a marked suppression in such a payload passes: {v:?}");
    assert_eq!(marked, 1, "a marked suppression in such a payload counts: marked {marked}");
    ```
  - setup (d): `src = "#[cfg_attr(any(), deprecated, doc = f::<u8, u16>())]\npub fn a() {}\n"`
  - action (d): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (d): `v.len() == 1` with the message
    `"a declaration in such a payload is flagged: {v:?}", and
    `v[0].snippet == "#[cfg_attr(any(), deprecated, doc = f::<u8, u16>())]"`
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs`.

- [x] 3.5

### Task 3.6: Parse the `cfg_attr` payload with `syn` and fail closed

The fifth holistic review (`reviewers/r_gpt`) rejected with one soundness
finding. A comparison inside a payload item (`doc = 1 < 2`) raised the
angle-bracket depth of the splitter from task 3.5. The next comma was then no
separator, one combined segment failed to parse, and the sibling
`allow(deprecated)` was dropped. This task removes the manual splitter.
`syn` parses the payload. An attribute whose payload does not parse is a
violation, because the lint cannot check it.

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Write the two new tests of the Tests block first. Run them. Both fail
   today.
2. Replace `cfg_attr_payload` with this function. It returns an `Option`
   again:

   ```rust
   /// The attributes that the `cfg_attr` list in `tokens` carries after its
   /// condition. The condition ends at the first top-level comma. `syn` parses
   /// the payload as comma-separated `Meta` values, so a `<` inside one item
   /// (`f::<u8, u16>()`, `1 < 2`) is not a separator. Returns `None` when the
   /// payload does not parse.
   fn cfg_attr_payload(tokens: &TokenStream) -> Option<Vec<syn::Meta>> {
       use syn::parse::Parser;
       let mut payload = TokenStream::new();
       let mut trees = tokens.clone().into_iter();
       for tree in trees.by_ref() {
           if let TokenTree::Punct(punct) = &tree
               && punct.as_char() == ','
           {
               break;
           }
       }
       payload.extend(trees);
       let metas = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
           .parse2(payload)
           .ok()?;
       Some(metas.into_iter().collect())
   }
   ```

3. Replace `meta_matches` with this function. It returns `Option<bool>`:

   ```rust
   /// `Some(matches)` when `leaf` holds for `meta`, or for one attribute that
   /// a `cfg_attr` list carries after its condition, at any nesting depth.
   /// `None` when the payload of such a list does not parse: the lint cannot
   /// check the attribute.
   fn meta_matches(meta: &syn::Meta, leaf: fn(&syn::Meta) -> bool) -> Option<bool> {
       if leaf(meta) {
           return Some(true);
       }
       let syn::Meta::List(list) = meta else {
           return Some(false);
       };
       if !path_is(&list.path, "cfg_attr") {
           return Some(false);
       }
       let mut unparsable = false;
       for item in cfg_attr_payload(&list.tokens)? {
           match meta_matches(&item, leaf) {
               Some(true) => return Some(true),
               Some(false) => {}
               None => unparsable = true,
           }
       }
       if unparsable {
           None
       } else {
           Some(false)
       }
   }
   ```

4. Add this constant below `REMEDY`:

   ```rust
   /// Suffix for an attribute whose `cfg_attr` payload does not parse. The
   /// lint cannot check that attribute, so it reports it.
   const UNPARSABLE_CFG_ATTR: &str =
       "[cfg_attr payload does not parse: lint-no-deprecated cannot check this attribute]";
   ```

5. Delete `is_suppression`. In `visit_attribute`, compute `line` and the
   trimmed `source` line once at the top. Then run three independent `if`
   blocks:
   - `meta_matches(&attr.meta, meta_declares_deprecated) == Some(true)`:
     push the declaration `Violation` (file, line, `source`), as today.
   - `meta_matches(&attr.meta, meta_suppresses_deprecated) == Some(true)`:
     the suppression block of the earlier tasks, unchanged (free-candidate
     selection, `marked`, or the `Violation` with `REMEDY`).
   - the declared result or the suppression result is `None`: push a
     `Violation` with the file, the line, and the snippet
     `format!("{source} {UNPARSABLE_CFG_ATTR}")`.
6. In the module doc comment, append this sentence to the end of the
   paragraph that starts `//! The scan is a `syn` AST walk.`:
   `A `cfg_attr` payload that does not parse is reported as a violation.`
7. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
   tests of tasks 1.1 to 3.5 pass without an edit.
8. Run `cargo fmt --check --all` and
   `cargo clippy -p xtask --all-targets -- -D warnings`.
9. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
   `lint-no-deprecated: OK (no violations)` and exits 0. If it reports a
   `cfg_attr payload does not parse` violation in a real file, STOP and
   report that file and line. Do not change the file.
10. Commit the one repository file. `REMEDY` and the error templates stay,
    so the probe evidence does not change.

**Tests:** (command for each test:
`cargo test -p xtask lint_no_deprecated::tests::` with the test name
appended. "Before" is the result before step 2.)
- `cfg_attr_payload_uses_the_syn_parser` (four arrangements in one test)
  - setup (a): `src = "#[cfg_attr(any(), allow(deprecated), doc = f::<u8, u16>())]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"a turbofish inside a payload item is not a separator: {v:?}"`
  - setup (b): `src = "#[cfg_attr(any(), doc = 1 < 2, allow(deprecated))]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): `v.len() == 1` with the message
    `"a comparison inside a payload item is not a separator: {v:?}", and
    `v[0].line == 1`
  - setup (c): `src = "// allow-deprecated: legacy\n#[cfg_attr(any(), doc = 1 < 2, allow(deprecated))]\npub fn a() {}\n"`
  - action (c): `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert (c):
    ```rust
    assert!(v.is_empty(), "a marked suppression after a comparison passes: {v:?}");
    assert_eq!(marked, 1, "a marked suppression after a comparison counts: marked {marked}");
    ```
  - setup (d): `src = "#[cfg_attr(any(), doc = 1 < 2, deprecated)]\npub fn a() {}\n"`
  - action (d): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (d): `v.len() == 1` with the message
    `"a declaration after a comparison is flagged: {v:?}", and
    `v[0].snippet == "#[cfg_attr(any(), doc = 1 < 2, deprecated)]"`
  - before: FAIL
- `unparsable_cfg_attr_payload_is_a_violation` (two arrangements in one test)
  - setup (a): `src = "#[cfg_attr(any(), allow(deprecated) junk)]\npub fn a() {}\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a):
    ```rust
    assert_eq!(v.len(), 1, "a cfg_attr payload that does not parse is a violation: {v:?}");
    assert_eq!(v[0].line, 1, "the attribute is on line 1: {v:?}");
    assert!(v[0].snippet.contains("does not parse"), "the snippet names the cause: {:?}", v[0].snippet);
    ```
  - setup (b): `src = "#[cfg_attr(all(), cfg_attr(any(), doc = 1 2, allow(deprecated)))]\npub fn a() {}\n"`
  - action (b): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (b): the same three asserts
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `grep -c 'fn is_suppression' scripts/xtask/src/lint_no_deprecated.rs`
  prints 0.
- `grep -c 'angle_depth' scripts/xtask/src/lint_no_deprecated.rs` prints 0.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs`.

- [x] 3.6

### Task 3.7: Honor a marker after a byte-order mark or a shebang

The sixth holistic review (`reviewers/r_gpt`) rejected with one finding. A
valid marker directly above an attribute was reported as a violation in two
cases. A leading byte-order mark (U+FEFF) is not whitespace, so the
comment-only check of the first line failed. A shebang line confused the
scanner state of the next line. Both cases fail closed (a false violation),
but the spec counts that marker as valid. This task closes the finding.

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Write the two new tests of the Tests block first. Run them. Both fail
   today.
2. In `scan_src`, add this statement before the call of `syn::parse_file`:

   ```rust
   let src = src.strip_prefix('\u{feff}').unwrap_or(src);
   ```

   Add this sentence to the doc comment of `scan_src`: `A leading byte-order
   mark is removed first, so it does not sit in front of a marker on the
   first line.`
3. Change the signature of `line_start_states` to
   `fn line_start_states(lines: &[&str], shebang: bool) -> Vec<ScanState>`.
   When `shebang` is true, the first line (index 0) is not scanned: the state
   after it stays `ScanState::Normal`, because a shebang line is not Rust
   code. Use this body:

   ```rust
   let mut states = Vec::with_capacity(lines.len() + 1);
   let mut state = ScanState::Normal;
   states.push(state);
   for (index, line) in lines.iter().enumerate() {
       if !(shebang && index == 0) {
           scan_line(line, &mut state, &mut |_| {});
       }
       states.push(state);
   }
   states
   ```

   Add this sentence to its doc comment: `When `shebang` is true, the first
   line is not scanned, so the line after a shebang starts in `Normal`.`
4. In `scan_src`, set the field `starts` of the visitor to
   `line_start_states(&lines, file.shebang.is_some())`. `syn::File` has the
   field `shebang: Option<String>`.
5. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
   tests of tasks 1.1 to 3.6 pass without an edit.
6. Run `cargo fmt --check --all` and
   `cargo clippy -p xtask --all-targets -- -D warnings`.
7. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
   `lint-no-deprecated: OK (no violations)` and exits 0.
8. Commit the one repository file. `REMEDY` and the error templates stay,
   so the probe evidence does not change.

**Tests:** (command for each test:
`cargo test -p xtask lint_no_deprecated::tests::` with the test name
appended. "Before" is the result before step 2.)
- `marker_after_a_leading_bom_is_a_marker`
  - setup: `src = "\u{feff}// allow-deprecated: external API\n#[allow(deprecated)]\npub fn a() {}\n"`
  - action: `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert:
    ```rust
    assert!(v.is_empty(), "a leading byte-order mark does not hide a marker: {v:?}");
    assert_eq!(marked, 1, "the marker after a byte-order mark counts: marked {marked}");
    ```
  - before: FAIL
- `marker_after_a_shebang_is_a_marker`
  - setup: `src = "#!/usr/bin/env -S 'rust-script'\n// allow-deprecated: external API\n#[allow(deprecated)]\npub fn a() {}\n"`
  - action: `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert:
    ```rust
    assert!(v.is_empty(), "a shebang line does not hide a marker: {v:?}");
    assert_eq!(marked, 1, "the marker after a shebang counts: marked {marked}");
    ```
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `grep -c "strip_prefix('\\\\u{feff}')" scripts/xtask/src/lint_no_deprecated.rs`
  prints 1.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs`.

- [x] 3.7

### Task 3.8: Check the attributes of an item that `syn` keeps as tokens

The seventh holistic review (`reviewers/r_gpt`) rejected with one soundness
finding. When `syn` cannot parse an item, it keeps the whole item as a token
stream (`Item::Verbatim`). The outer attributes in front of that item stay in
that stream. The default walk does not enter the stream, so a suppression
there was neither reported nor counted. The conductor reproduced it with the
binary at `6afa4b97a` (probe V1 in `$EV/verification-probes-final.txt`):
`#[allow(deprecated)]` above `pub use {::std::sync::ONCE_INIT};` passed the
lint. This task closes the finding for every `Verbatim` variant that can hold
attributes.

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Write the two new tests of the Tests block first. Run them. Both fail
   today.
2. Move the body of `visit_attribute` into a new method
   `fn check_attribute(&mut self, attr: &syn::Attribute)` of the visitor.
   `visit_attribute` then calls `self.check_attribute(attr)` and
   `syn::visit::visit_attribute(self, attr)`. The behavior stays the same.
3. Add the five visit methods of the code block below to the
   `impl syn::visit::Visit<'_> for DeprecatedVisitor<'_>` block. Add
   `check_verbatim` to the inherent `impl DeprecatedVisitor<'_>` block, next
   to `check_attribute`. A trait impl block rejects a method that is not a
   member of the trait. (Correction after the implementation: the first
   version of this step put `check_verbatim` in the trait block and called
   `parse_outer.parse2(tokens.clone())` directly. `Parser::parse2` rejects a
   stream with tokens left over, and the item body follows the attributes.
   The code below is the implemented form.)

   ```rust
   /// Leading outer attributes of a node that `syn` could not parse and
   /// kept as tokens (a `Verbatim` variant). The default walk does not enter
   /// that token stream, so the attributes in front of the node stay unseen.
   fn check_verbatim(&mut self, tokens: &TokenStream) {
       use syn::parse::Parser;
       // `Parser::parse2` rejects a stream with left-over tokens, so the
       // item's remaining tokens are consumed after the outer attributes.
       let attrs = (|input: syn::parse::ParseStream<'_>| {
           let attrs = syn::Attribute::parse_outer(input)?;
           input.parse::<TokenStream>()?;
           Ok(attrs)
       })
       .parse2(tokens.clone());
       if let Ok(attrs) = attrs {
           for attr in &attrs {
               self.check_attribute(attr);
           }
       }
   }

   fn visit_item(&mut self, item: &syn::Item) {
       if let syn::Item::Verbatim(tokens) = item {
           self.check_verbatim(tokens);
       }
       syn::visit::visit_item(self, item);
   }

   fn visit_foreign_item(&mut self, item: &syn::ForeignItem) {
       if let syn::ForeignItem::Verbatim(tokens) = item {
           self.check_verbatim(tokens);
       }
       syn::visit::visit_foreign_item(self, item);
   }

   fn visit_impl_item(&mut self, item: &syn::ImplItem) {
       if let syn::ImplItem::Verbatim(tokens) = item {
           self.check_verbatim(tokens);
       }
       syn::visit::visit_impl_item(self, item);
   }

   fn visit_trait_item(&mut self, item: &syn::TraitItem) {
       if let syn::TraitItem::Verbatim(tokens) = item {
           self.check_verbatim(tokens);
       }
       syn::visit::visit_trait_item(self, item);
   }

   fn visit_expr(&mut self, expr: &syn::Expr) {
       if let syn::Expr::Verbatim(tokens) = expr {
           self.check_verbatim(tokens);
       }
       syn::visit::visit_expr(self, expr);
   }
   ```

   `syn::Attribute::parse_outer` reads the leading `#[..]` attributes of the
   stream and stops at the first other token. If the stream starts with no
   attribute, the result is an empty vector.
4. In the module doc comment, append this sentence to the end of the
   paragraph that starts `//! The scan is a `syn` AST walk.`: `An attribute in
   front of an item that `syn` keeps as tokens is checked too.`
5. Run `cargo test -p xtask` (the whole crate). All tests pass, and the
   tests of tasks 1.1 to 3.7 pass without an edit.
6. Run `cargo fmt --check --all` and
   `cargo clippy -p xtask --all-targets -- -D warnings`.
7. Run `cargo xtask lint-no-deprecated` in the worktree. It prints
   `lint-no-deprecated: OK (no violations)` and exits 0. If it reports a new
   violation in a real file, STOP and report that file and line. Do not
   change the file.
8. Commit the one repository file. `REMEDY` and the error templates stay,
   so the probe evidence does not change.

**Tests:** (command for each test:
`cargo test -p xtask lint_no_deprecated::tests::` with the test name
appended. "Before" is the result before step 2.)
- `attribute_on_an_item_kept_as_tokens_is_flagged` (three arrangements in
  one test)
  - setup (a): `src = "#[allow(deprecated)]\npub use {::std::sync::ONCE_INIT};\n"`
  - action (a): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (a): `v.len() == 1` with the message
    `"an attribute on an item that syn keeps as tokens is flagged: {v:?}", and
    `v[0].line == 1`
  - setup (b): `src = "// allow-deprecated: legacy\n#[allow(deprecated)]\npub use {::std::sync::ONCE_INIT};\n"`
  - action (b): `let (v, marked) = scan_src(src, "synthetic.rs").expect("snippet parses");`
  - assert (b):
    ```rust
    assert!(v.is_empty(), "a marked attribute on such an item passes: {v:?}");
    assert_eq!(marked, 1, "a marked attribute on such an item counts: marked {marked}");
    ```
  - setup (c): `src = "#[deprecated]\npub use {::std::sync::ONCE_INIT};\n"`
  - action (c): `lint_no_deprecated_src(src, "synthetic.rs")`
  - assert (c): `v.len() == 1`, and `v[0].snippet == "#[deprecated]"`
  - before: FAIL
- `fifth_unmarked_suppression_on_such_an_item_fails`
  - setup: `let root = tempfile::tempdir().expect("temporary dir");`
    `seed_ratchet(root.path(), 4);`
    `seed_source(root.path(), "crates/x/src/a.rs", &format!("{}#[allow(deprecated)]\npub use {{::std::sync::ONCE_INIT}};\n", marked_suppressions(4)));`
  - action: `lint_no_deprecated(root.path())`
  - assert:
    ```rust
    let v = lint_no_deprecated(root.path())
        .expect("per-site violations come before the ratchet");
    assert_eq!(v.len(), 1, "the fifth suppression is reported: {v:?}");
    assert_eq!(v[0].line, 13, "the fifth suppression is on line 13: {v:?}");
    ```
  - before: FAIL

**Acceptance:**
- `cargo test -p xtask` exits 0.
- `cargo fmt --check --all` and
  `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `cargo xtask lint-no-deprecated` in the worktree exits 0.
- `grep -c 'fn check_verbatim' scripts/xtask/src/lint_no_deprecated.rs`
  prints 1.
- `git -C "$WT" status --short` is empty after the commit.
- The commit changes only `scripts/xtask/src/lint_no_deprecated.rs`.

- [x] 3.8
