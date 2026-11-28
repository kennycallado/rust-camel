# Tasks: lint-macro-attributes

Single-phase change. All work is in `scripts/xtask/src/lint_no_deprecated.rs`
plus one whole-tree test there. Do NOT touch `crates/camel-dsl/src/mcp.rs` or
`crates/components/camel-component-mcp/**` (mission 632 owns them).

Build/test commands MUST run with
`export CARGO_TARGET_DIR=/home/shared/tmp/lint-macro-attributes/target`.
Never build in the main checkout.

## scripts/xtask

### Task 1.1: Reproduce the macro-body hole and add the token scan (visit_macro)

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Delete the test `macro_body_attribute_is_out_of_scope` (mission-625
   out-of-scope test; it asserts the behavior this change reverses).
2. Write the failing reproduction test `suppression_inside_macro_rules_body_is_flagged`
   in `mod tests` (see Tests below). Run it, confirm it FAILS because
   `scan_src` reports no violation (this is the bd `rc-12g39` counter-example).
3. Add the const `MACRO_BODY: &str = "[attribute inside a macro body]"` next
   to `REMEDY`, with a doc comment stating it names the location of an
   attribute found inside a macro definition body or macro invocation.
4. Add one flat import, `use proc_macro2::Delimiter;`, in sorted position
   with the existing proc_macro2 imports (lines 38-39, before
   `use proc_macro2::TokenStream;`). `TokenTree` is already imported. Do
   NOT import `Group`, `Punct`, or `Spacing`: the walker binds them through
   the `TokenTree::Group` / `TokenTree::Punct` variants and never names
   those types, the scan accepts any spacing and never reads it, and an
   unused import fails the `-D warnings` acceptance below.
5. Add `fn walk_macro_trees(&mut self, trees: &[TokenTree])` (with a `///`
   doc comment, as every fn in this file carries) to
   `impl DeprecatedVisitor`: iterate `trees`; for `TokenTree::Group` recurse
   into `group.stream().into_iter().collect::<Vec<_>>()`; for
   `TokenTree::Punct` with `as_char() == '#'` (ANY spacing — the fallback
   parser spells the `#` of an inner attribute `#![..]` as `Spacing::Joint`)
   look at the following trees: skip one `Punct('!')` if present, then if the
   next tree is a `Group` with `Delimiter::Bracket`, parse its
   `stream()` with `syn::Meta::parse.parse2(..)` (via function-local
   `use syn::parse::Parse;` and `use syn::parse::Parser;` at the top of
   `walk_macro_trees`, the file's local-trait-import style; on the
   pinned syn 3.0.9 `Meta::parse` is the `Parse` trait's function and
   does not resolve with `Parser` alone) and on `Ok(meta)` call
   `self.check_macro_attribute(&meta, punct.span().start().line)`.
   A parse `Err` yields NO finding (matcher junk, index brackets).
6. Add `fn check_macro_attribute(&mut self, meta: &syn::Meta, line: usize)`
   (with a `///` doc comment) to the same impl: classify with the
   existing `meta_matches`,
   `meta_declares_deprecated`, `meta_suppresses_deprecated`; read the snippet
   source from `self.lines` at `line` (trimmed) exactly like
   `check_attribute`; then: `declared == Some(true)` → push violation with
   snippet `format!("{source} {MACRO_BODY}")`; `suppressed == Some(true)` →
   marker candidates `own_marker`/`above_marker` with the shared
   `used_markers` (a free marker → `marked += 1`; no free marker → violation
   with snippet `format!("{source} {REMEDY} {MACRO_BODY}")`);
   `declared.is_none() || suppressed.is_none()` → violation with snippet
   `format!("{source} {UNPARSABLE_CFG_ATTR} {MACRO_BODY}")`.
7. Override `visit_macro` in the `syn::visit::Visit` impl:
   clone `mac.tokens` into a `Vec<TokenTree>`, call
   `self.walk_macro_trees(&trees)`, then
   `syn::visit::visit_macro(self, mac)`. This single override covers
   `macro_rules!` definitions (`ItemMacro`), item, statement, expression,
   pattern, and type-position invocations, with no double count (syn never
   descends into token streams on its own).
8. Rewrite the module doc paragraph that says "An attribute that a macro body
   spells is out of scope (bd rc-12g39)" so it states: macro definition
   bodies and macro invocation token streams are scanned token-level, every
   nested group is entered, string literals are never entered, a token
   sequence is an attribute only when a `#` punct (any spacing) is followed by
   an optional `!` and a bracket group parsing as one `Meta`, and a
   metavariable pass-through (`#[$m]`, `#[allow($l)]`) is not a concrete
   spelling and stays unscanned while a `cfg_attr` with a metavariable
   payload is a violation.
9. Run the test from step 2 and every pre-existing test in the file; all green.

**Tests:**
- `suppression_inside_macro_rules_body_is_flagged`: setup — src
  `"macro_rules! helper {\n    () => {\n        #[allow(deprecated)]\n        pub fn extra() {}\n    };\n}\n"`
  (the bd `rc-12g39` counter-example; attribute on line 3) → action —
  `scan_src(src, "synthetic.rs")` → assert — exactly 1 violation with
  `line == 3`, `file == "synthetic.rs"`, and `snippet` containing both the
  source line text `#[allow(deprecated)]` and the note
  `[attribute inside a macro body]`; and `marked == 0`.
  Command: `cargo test -p xtask suppression_inside_macro_rules_body_is_flagged`.
  Expected: FAILS before step 5–7 exist, PASSES after.

**Acceptance:**
- `cargo test -p xtask lint_no_deprecated` all green (old tests unbroken,
  repro green).
- `cargo fmt --check --all` exit 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `! grep -q macro_body_attribute_is_out_of_scope scripts/xtask/src/lint_no_deprecated.rs`
  exits 0 (old test gone; `grep -c` exits 1 on zero matches, so it is not
  an exit-code gate).

- [x] 1.1

### Task 1.2: Scan-coverage and false-positive test suite

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Add the tests named below to `mod tests`, each with the module's existing
   doc-comment-over-test style (a `///` line stating the guarded property).
2. `suppression_inside_macro_invocation_is_flagged`: src
  `"macro_rules! emit { ($($t:tt)*) => { $($t)* }; }\nemit! {\n    #[allow(deprecated)]\n    pub fn extra() {}\n}\n"`
   — the invocation token stream spells the suppression; assert exactly 1
   violation, `line == 3`, snippet contains `[attribute inside a macro body]`.
3. `inner_suppression_inside_macro_body_is_flagged`: src
  `"macro_rules! m { () => {\n    mod inner {\n        #![allow(deprecated)]\n    }\n}; }\n"`
   — assert exactly 1 violation on the `#![allow(deprecated)]` line (line 3),
   snippet contains `[attribute inside a macro body]`. This pins the
   any-spacing rule (the `#` of `#!` is `Spacing::Joint` in the fallback
   parser) — expert bless finding F1.
4. `declaration_inside_macro_rules_body_is_flagged`: src
  `"macro_rules! m { () => {\n    #[deprecated]\n    pub fn old() {}\n}; }\n"`
   — assert exactly 1 violation, `line == 2`, snippet contains the source
   line `#[deprecated]` and `[attribute inside a macro body]`, and does NOT
   contain `needs // allow-deprecated`.
5. `marked_macro_body_suppression_passes_and_counts`: src
  `"macro_rules! m { () => {\n    // allow-deprecated: legacy Foo::bar\n    #[allow(deprecated)]\n    pub fn old() {}\n}; }\n"`
   (reason names the deprecated item — marker-reason requirement) → use
  `scan_src` and assert violations empty and `marked == 1`.
6. `string_literal_mentioning_the_attribute_stays_invisible`: src
  `"macro_rules! m { () => {\n    let _s = \"#[allow(deprecated)]\";\n}; }\n"`
   → assert violations empty and `marked == 0` (token-level: `Literal` trees
   are never entered).
7. `token_matching_macro_invocation_is_not_flagged`: two sources scanned
   separately — an expression-position invocation of a token-matching macro,
  `"fn f() { assert_eq!(1 + 1, 2); }\n"`, and a definition whose matcher
   holds a meta fragment, `"macro_rules! attrs { ($(#[$m:meta])*) => { $(#[$m])* }; }\n"`
   → assert both scans report no violation (token soup and matcher junk never
   parse as one `Meta`).
8. `doc_comment_inside_macro_body_is_not_flagged`: src
  `"macro_rules! m { () => {\n    /// Deprecated since forever.\n    pub fn f() {}\n}; }\n"`
   → assert no violation (fallback renders the doc comment as a `doc`
   attribute; matches no predicate).
9. `clippy_namespaced_allow_is_not_a_suppression`: src
  `"macro_rules! m { () => {\n    #[allow(clippy::deprecated)]\n    pub fn f() {}\n}; }\n"`
   → assert no violation and `marked == 0` (nested path `clippy::deprecated`
   has two segments; `path_is` is false).
10. `unparsable_cfg_attr_inside_macro_body_is_flagged`: src
    `"macro_rules! m { ($a:meta) => {\n    #[cfg_attr(all(), $a)]\n    pub fn f() {}\n}; }\n"`
    (a `cfg_attr` whose payload is a metavariable does not parse) → assert
    exactly 1 violation, `line == 2`, snippet contains `does not parse`
    and `[attribute inside a macro body]`, and does NOT contain
    `needs // allow-deprecated`.
11. Run the whole test module; confirm all green and no false positive
    against any pre-existing test.

**Tests:** the nine listed above are the executable specs (five of them are
the mission's prescribed names — invocation, declaration, marked, string
literal, clippy-namespaced; `inner_suppression_inside_macro_body_is_flagged`,
`token_matching_macro_invocation_is_not_flagged`, and
`doc_comment_inside_macro_body_is_not_flagged` are additional scenario
guards required by the blessed delta, and
`unparsable_cfg_attr_inside_macro_body_is_flagged` guards the delta's
requirement sentence that a `cfg_attr` with a metavariable payload is a
violation); each uses
`scan_src(src, "synthetic.rs")` (or `lint_no_deprecated_src` for the
violation-only assertions), asserting exact violation counts, lines, snippet
contents, and `marked` counts as stated in the steps. This task adds no
code: the `///` doc comments on `walk_macro_trees` and
`check_macro_attribute` come with Task 1.1.
Command: `cargo test -p xtask lint_no_deprecated`.
Expected: all FAIL-red is not applicable — these tests accompany no new code;
they must PASS against the Task 1.1 implementation, and each guards one
delta scenario (if any FAILS, that is a real defect to fix in this task, not
a test to weaken).

**Acceptance:**
- `cargo test -p xtask lint_no_deprecated` all green.
- `cargo fmt --check --all` exit 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- All seven prescribed test names from mission order 633 now exist in the
  file: `suppression_inside_macro_rules_body_is_flagged` (Task 1.1);
  `suppression_inside_macro_invocation_is_flagged`,
  `declaration_inside_macro_rules_body_is_flagged`,
  `marked_macro_body_suppression_passes_and_counts`,
  `string_literal_mentioning_the_attribute_stays_invisible`, and
  `clippy_namespaced_allow_is_not_a_suppression` (this task);
  `lint_own_fixtures_do_not_self_flag_after_macro_scan` (Task 1.3).
  `token_matching_macro_invocation_is_not_flagged` is an additional scenario
  guard, not one of the seven.

- [x] 1.2

### Task 1.3: Whole-tree self-flag guard and real-tree ratchet evidence

**Files:**
- `scripts/xtask/src/lint_no_deprecated.rs` (modified)

**Steps:**
1. Add the test `lint_own_fixtures_do_not_self_flag_after_macro_scan` to
   `mod tests`: resolve the workspace root as
  `Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("scripts dir").parent().expect("workspace root").to_path_buf()`,
   call the public `lint_no_deprecated(&root)`, assert the result is `Ok` and
   the violation list is empty (the widened scan finds nothing new in the
   real tree; the one real marked site passes the ratchet at 1). Note in the
   test's doc comment that this is the whole-tree form of the preserved
   include_str fixture test.
2. Run the real lint on the worktree:
  `cargo run --quiet -p xtask -- lint-no-deprecated` (with the mandated
   CARGO_TARGET_DIR) — must exit 0 with no violation, marked count 1.
   If it reports a NEW site in this repo, that is a finding of this change:
   delete the spelling in the owning file (never suppress, never raise the
   ratchet) and record it in the report. A site under the mission-632
   paths (`crates/camel-dsl/src/mcp.rs`,
   `crates/components/camel-component-mcp/**`) is never edited: stop and
   file a bd issue (`discovered-from:rc-12g39`) instead.
3. Run the complete module test suite one final time.

**Tests:**
- `lint_own_fixtures_do_not_self_flag_after_macro_scan`: setup — the real
  workspace tree resolved from `CARGO_MANIFEST_DIR` → action —
  `lint_no_deprecated(root)` → assert — `Ok(violations)` with
  `violations.is_empty()`.
  Command: `cargo test -p xtask lint_own_fixtures_do_not_self_flag_after_macro_scan`.
  Expected: PASSES against the Task 1.1/1.2 state (the real tree holds no
  macro-body spelling); a failure means the widened scan found a real site —
  fix the site, not the test (a site under the mission-632 paths: stop and
  report, per step 2).

**Acceptance:**
- `cargo test -p xtask lint_no_deprecated` all green.
- `cargo run --quiet -p xtask -- lint-no-deprecated` exits 0 (count stays 1).
- `cargo fmt --check --all` exit 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exit 0.
- `scripts/xtask/ratchet-allow-deprecated.max` is UNCHANGED (still 1).

- [x] 1.3
