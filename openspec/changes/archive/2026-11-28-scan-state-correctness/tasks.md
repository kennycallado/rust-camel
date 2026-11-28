# Tasks: scan-state-correctness

Notes for every task:
- Run all cargo commands with `export CARGO_TARGET_DIR=/home/shared/tmp/scan-state-correctness/target`.
- Repo root for every task: the worktree `/home/shared/rust-camel-worktrees/scan-state-correctness`.
- Do NOT touch `crates/components/camel-sql/**`, `crates/camel-core/src/**`, `.opencode/agents/*`, `.opencode/plugins/fleet.js`, `opencode.json`. Only `scripts/xtask/src/**` files named in the task.
- Reproduce-first: the tests marked `[red]` are authored and RUN against the unfixed code FIRST, inside the same task, before the fix is applied; record the failure output (assertion mismatch or compile error) in the task report. The mission requires a failing test for EACH bug against the current code: bug rc-1vwdr (nested comments) reds = `nested_block_comment_closes_only_at_the_outer_terminator` (fixture 2), `token_after_an_inner_terminator_stays_in_comment_context`, `marker_text_in_a_nested_block_comment_is_not_a_marker`; bug rc-t8scv (non-ASCII lifetimes) reds = `non_ascii_lifetime_is_not_a_char_literal`, `marker_shaped_text_after_a_non_ascii_lifetime_stays_in_the_string`. All red assertions compile against the current code (no reference to the future `BlockComment(usize)` shape); the recorded reds are assertion failures, not build errors.
- Pin: tests marked `[pin]` PASS on the unfixed code and must still pass after the fix (they guard against overreach).
- Pre-change baseline (recorded at dispatch, saved under `/home/shared/tmp/scan-state-correctness/baseline/`): `lint-no-deprecated` OK (no violations), `lint-cancel-tokens` OK (7 sites = max 7), `lint-unsafe-safety` OK (no violations), `lint-test-sleep` OK (471 findings = max 471). Final acceptance re-runs all four; counts must equal these.
- The `rg` acceptance checks are whole-file and literal. After the change these strings appear nowhere (code, doc comments and test comments included): `is_ascii_alphanumeric` in `scan_state.rs`; `rc-1vwdr` in `lint_no_deprecated.rs`; `raw_string_opener` under `scripts/xtask/src/`; `ScanState::BlockComment` in `main.rs`. Name the bd ids in the task report, not in those files.

## xtask scanner

### Task 1.1: Reproduce and fix both scanner bugs (nesting depth + Unicode lifetime rule)

**Files:**
- `scripts/xtask/src/scan_state.rs` (modified — tests + `ScanState` + `scan_line`)
- `scripts/xtask/src/main.rs` (modified — two-line interim compile fix in `analyze_unsafe_line` only; Task 1.2 deletes it)
- `scripts/xtask/src/lint_no_deprecated.rs` (modified — tests + stale comment removal)

**Steps:**
1. Author all Tests below: the scanner-level tests in `mod tests` of `scan_state.rs` (reusing the existing `events(src)` helper), the lint-level tests in `mod tests` of `lint_no_deprecated.rs` (after the existing `marker_text_in_literal_or_block_comment_is_not_a_marker` / `marker_after_block_comment_is_a_marker` tests, ~lines 1016-1140, using the existing `lint_no_deprecated_src` / `scan_src` helpers).
2. Run `cargo test -p xtask --bin xtask` and RECORD the red evidence in the task report: the five `[red]` tests fail (assertion mismatches); the five `[pin]` tests pass. This is the reproduce-first evidence for bd rc-1vwdr and bd rc-t8scv.
3. Apply the nesting fix: change the variant `BlockComment` to `BlockComment(usize)` (derive list stays `#[derive(Debug, Clone, Copy, PartialEq)]`). In `scan_line`'s `Normal` arm, `'/'` + peek `'*'` sets `ScanState::BlockComment(1)` (consume both chars). Replace the `BlockComment` arm: on `'/'` + peek `'*'` set `BlockComment(d + 1)` and consume both chars; on `'*'` + peek `'/'` set `BlockComment(d - 1)` and consume both chars; if `d - 1 == 0` set `ScanState::Normal`. Other chars consumed unchanged. Depth persists across lines (state is caller-owned).
4. Keep the crate compiling. `analyze_unsafe_line` in `main.rs` still constructs and matches the unit variant, so the previous step breaks it with E0308 (`*state = ScanState::BlockComment;`, ~line 2858) and E0532 (`ScanState::BlockComment =>`, ~line 2920). Apply exactly two edits there: `*state = ScanState::BlockComment;` becomes `*state = ScanState::BlockComment(1);`, and `ScanState::BlockComment =>` becomes `ScanState::BlockComment(_) =>`. The inline machine keeps its old behaviour until Task 1.2 removes it. Change nothing else in `main.rs`.
5. Apply the lifetime fix: in the apostrophe arm, replace the first `is_lifetime` conjunct `next.map(|c| c.is_ascii_alphanumeric() || c == '_')` with `next.map(|c| c.is_alphabetic() || c == '_')`. Keep the second conjunct (`!matches!(tmp.peek(), Some('\'') | Some('\\'))`) and the surrounding logic byte-for-byte identical. Update the arm's comment: the identifier test is Unicode-alphabetic (a near-superset of `XID_Start`; `char::is_xid_start` is not on stable rustc), not ASCII.
6. In `lint_no_deprecated.rs`, delete the stale doc-comment lines `/// Limitation: the shared scanner does not track nested block comments` / `/// (bd rc-1vwdr). A line comment after the inner close of a nested block` / `/// comment counts as code context.` on `line_comment_start` (~lines 300-302). Change nothing else in that file outside `mod tests`.
7. Run `cargo test -p xtask --bin xtask` — every test green, including the pre-existing suite (`block_comment_spans_lines`, `tracker_*`, `lifetime_is_not_char_literal`, etc.).

**Tests:**

Scanner-level (in `scan_state.rs` `mod tests`; `events(src)` runs `scan_line` over all lines and collects braces):
- `nested_block_comment_closes_only_at_the_outer_terminator` [red: fixture 2]
  - setup: none
  - action: `let ev1 = events("/* /* inner */ still comment */ {");` then `let ev2 = events("/* /* inner */ { still comment");` with states captured via a manual `scan_line` loop per fixture
  - assert: `ev1 == vec![Brace::Open]` and its final state is `ScanState::Normal` (outer `*/` really closed the comment; this half is a pin that passes on the unfixed code too); `ev2 == vec![]` and its final state is NOT `ScanState::Normal` (assert with `!matches!(state, ScanState::Normal)` — the brace after the INNER `*/` stays comment context and the outer comment is still open)
  - command: `cargo test -p xtask --bin xtask nested_block_comment_closes_only_at_the_outer_terminator`
  - expected before the fix: FAIL on `ev2` (unit variant closes at the inner `*/`, so the `{` counts: `vec![Brace::Open]`, state `Normal`)
- `token_after_an_inner_terminator_stays_in_comment_context` [red]
  - setup: none
  - action: scan line `"/* outer /* inner */ } // not code"` alone, capture state; then scan the full source `"/* outer /* inner */ } // not code\n*/\nfn a() { }"` through `events`
  - assert: after line 1 alone the state is NOT `ScanState::Normal` (assert with `!matches!`); `events("/* outer /* inner */ } // not code\n*/\nfn a() { }") == vec![Brace::Open, Brace::Close]` (the `}` after the inner `*/` is NOT counted; the outer comment closes only at line 2's `*/`); final state `ScanState::Normal`
  - command: `cargo test -p xtask --bin xtask token_after_an_inner_terminator_stays_in_comment_context`
  - expected before the fix: FAIL (unit variant counts the `}`: `vec![Brace::Close, Brace::Open, Brace::Close]`, line-1 state `Normal`)
- `non_ascii_lifetime_is_not_a_char_literal` [red]
  - setup: none
  - action: `events("fn f<'αβ>(s: &str) { let s = \"'x';\" }")`
  - assert: `vec![Brace::Open, Brace::Close]` and final state `ScanState::Normal` — `'αβ` is a lifetime, so the following string stays string context and its content apostrophe never flips the machine into `CharLit`
  - command: `cargo test -p xtask --bin xtask non_ascii_lifetime_is_not_a_char_literal`
  - expected before the fix: FAIL (`is_ascii_alphanumeric` rejects `α`, scanner enters `CharLit`, swallows the `{`, returns `vec![]`)
- `char_literal_forms_are_still_char_literals` [pin]
  - setup: none
  - action: `events("let a = '\\n'; let b = 'x'; let c = '\\u{1F600}'; let d = '\\''; let e = '{';")`
  - assert: `vec![]` — all five char-literal forms keep literal classification, so no brace event is ever emitted on the line (a desynchronised form would leak `{`/`}` or quote-state into code context and emit events)
  - command: `cargo test -p xtask --bin xtask char_literal_forms_are_still_char_literals`
  - expected before the fix: PASS
- `ascii_lifetime_and_static_are_still_detected` [pin]
  - setup: none
  - action: `events("fn a<'a, 'b>(x: &'a str, y: &'static str, z: &'_ str) { }")` and `events("let s = 'x';")`
  - assert: first `vec![Brace::Open, Brace::Close]`; second `vec![]` (one-char literal keeps its char-literal classification)
  - command: `cargo test -p xtask --bin xtask ascii_lifetime_and_static_are_still_detected`
  - expected before the fix: PASS

Lint-level (in `lint_no_deprecated.rs` `mod tests`; harnesses `lint_no_deprecated_src(src, "synthetic.rs") -> Result<Vec<Violation>, String>` and `scan_src(src, "synthetic.rs") -> Result<(Vec<Violation>, usize), String>`):
- `marker_text_in_a_nested_block_comment_is_not_a_marker` [red]
  - setup: none
  - action: `let src = "/* /* inner */\n// allow-deprecated: fake */\n#[allow(deprecated)]\npub fn a() {}\n"; lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` and `v[0].line == 3` (the marker-shaped text on line 2 sits inside the outer comment, which closes only at that line's `*/`, so it is not an above-marker)
  - command: `cargo test -p xtask --bin xtask marker_text_in_a_nested_block_comment_is_not_a_marker`
  - expected before the fix: FAIL (unit variant closes the comment at line 1's inner `*/`, so line 2 reads as a valid comment-only above-marker and `v` is empty)
- `text_after_an_inner_block_comment_close_stays_in_comment_context` [pin — passes before and after, for different reasons: before, the marker is rejected by the comment-only-line rule; after, additionally by comment context]
  - setup: none
  - action: `let src = "/* outer /* inner */ // allow-deprecated: fake */\n#[allow(deprecated)]\npub fn a() {}\n"; lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` and `v[0].line == 2`
  - command: `cargo test -p xtask --bin xtask text_after_an_inner_block_comment_close_stays_in_comment_context`
  - expected before the fix: PASS
- `marker_directly_after_a_nested_block_comment_is_a_marker` [pin — positive guard]
  - setup: none
  - action: `let src = "#[allow(deprecated)] /* /*x*/ */ // allow-deprecated: real nested\npub fn a() {}\n"; scan_src(src, "synthetic.rs")`
  - assert: `v.is_empty()` and `marked == 1` (depth returns to zero mid-line; the trailing line comment is a valid own-line marker)
  - command: `cargo test -p xtask --bin xtask marker_directly_after_a_nested_block_comment_is_a_marker`
  - expected before the fix: PASS
- `marker_shaped_text_after_a_non_ascii_lifetime_stays_in_the_string` [red]
  - setup: none
  - action: `let src = "#[allow(deprecated)] fn f<'αβ>() { let _ = \"'// allow-deprecated: fake\"; }\n"; lint_no_deprecated_src(src, "synthetic.rs")`
  - assert: `v.len() == 1` and `v[0].line == 1` (the string stays string context; its content is not a marker)
  - command: `cargo test -p xtask --bin xtask marker_shaped_text_after_a_non_ascii_lifetime_stays_in_the_string`
  - expected before the fix: FAIL (buggy scanner desynchronises and counts the suppression as marked; `v` is empty)
- `suppression_after_a_non_ascii_lifetime_still_takes_a_marker` [pin — positive guard]
  - setup: none
  - action: `let src = "// allow-deprecated: legacy Greek lifetime test\n#[allow(deprecated)] fn g<'α>() {}\n"; scan_src(src, "synthetic.rs")`
  - assert: `v.is_empty()` and `marked == 1`
  - command: `cargo test -p xtask --bin xtask suppression_after_a_non_ascii_lifetime_still_takes_a_marker`
  - expected before the fix: PASS

**Acceptance:**
- The step-2 report lists the red/pin evidence for all five `[red]` and five `[pin]` tests before the fix was applied.
- `cargo test -p xtask` exits 0 (all pre-existing tests plus the ten new ones).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `rg -n "rc-1vwdr" scripts/xtask/src/lint_no_deprecated.rs` has no hits.
- `rg -n "is_ascii_alphanumeric" scripts/xtask/src/scan_state.rs` has no hits.
- The four real-tree lint runs match the baseline counts in the Notes (no-deprecated OK / cancel-tokens 7 = 7 / unsafe-safety OK / test-sleep 471 = 471).

- [x] 1.1

### Task 1.2: One state machine — `scan_line_events` + rewrite `analyze_unsafe_line`

**Files:**
- `scripts/xtask/src/scan_state.rs` (modified)
- `scripts/xtask/src/main.rs` (modified)
- `scripts/xtask/src/lint_no_deprecated.rs` (NOT modified — it already calls the shared `scan_line`; no edit needed here)

**Steps:**
1. In `scan_state.rs`, add the public event API above `scan_line`:
   ```rust
   /// Token-level event emitted for characters in normal code context.
   /// Columns are CHAR indices (matching `UnsafeSite.col` and
   /// `LineComment.col` consumers); slicing uses byte offsets internally.
   pub enum ScanEvent<'a> {
       /// `{` / `}` at char column `usize`.
       Brace(Brace, usize),
       /// An ASCII identifier run (`[A-Za-z_][A-Za-z0-9_]*`) with its start char column.
       Ident(&'a str, usize),
       /// A `//` line comment: char column of the first `/` and the text after `//`.
       LineComment(usize, &'a str),
   }
   ```
2. Add `pub fn scan_line_events<'a>(line: &'a str, state: &mut ScanState, on_event: &mut impl FnMut(ScanEvent<'a>))` containing the FULL state machine currently in `scan_line` (with Task 1.1 depth and lifetime rule), extended to emit events. Column mechanics: iterate by byte offset (so `&line[byte_col..byte_end]` slicing stays on char boundaries), and derive every emitted column as `line[..byte_col].chars().count()`. In `Normal`, every `{`/`}` emits `Brace(b, char_col)`; an ASCII letter or `_` starts an ident run and emits `Ident(word_slice, char_col)` — spell the start test `c.is_ascii_alphabetic() || c == '_'` and the continuation test `c.is_ascii_alphabetic() || c.is_ascii_digit() || c == '_'` (never write `is_ascii_alphanumeric` in this file: the Task 1.1 acceptance greps the whole file) — and the run ends before any `r` at which the raw-string check (`'r'` + `#`* + `"`) succeeds, in which case the machine enters `RawStr` and no `Ident` is emitted for that run prefix (so `br"` / `cr"` stay raw strings and `r#unsafe` still reaches `is_raw_ident`); `//` emits `LineComment(char_col, text_after_slashes)` before entering `LineComment` state. Literal/comment states (`StringLit`, `CharLit`, `BlockComment`, `RawStr`, `LineComment`) emit nothing.
3. Rewrite `scan_line` as a wrapper: forward to `scan_line_events` with a closure that keeps only `ScanEvent::Brace(b, _)` and calls `on_brace(b)`. Do not change its signature or doc comment beyond noting it forwards.
4. In `main.rs`, rewrite `analyze_unsafe_line` (~line 2822) to consume `scan_line_events` instead of matching on `ScanState` itself: `ScanEvent::Brace(_, _)` → its existing `*depth += 1 / -= 1`; `ScanEvent::Ident(word, col)` → the existing `word == "unsafe" && !is_raw_ident(&chars, col)` check and `classify_unsafe(flat, line_offset + col + word.chars().count())`, pushing `(col, kind, *depth)`; `ScanEvent::LineComment(col, text)` → the existing `LineComment { col, text, is_doc: is_doc_comment(line.trim_start()) }` capture (the shared machine performs the state transition into `LineComment` itself; the handler only records the comment). Keep the `chars: Vec<char>` collection (needed by `is_raw_ident`) and the `final_depth` / `UnsafeSite` mapping untouched.
5. Delete `fn raw_string_opener` from `main.rs` (~line 2711) — its only caller was the inline machine. Keep `is_raw_ident`, `classify_unsafe`, `skip_unsafe_trivia`.
6. In `main.rs`, add the Test below inside `#[cfg(test)] mod tests` → `mod lint_unsafe_safety_tests` (~line 6886, where the unsafe-safety `violations(src)` helper lives; its `use super::*` already reaches `analyze_unsafe_line` and `scan_state`).
7. Run the full suite: `cargo test -p xtask` (Task 1.1's ten tests must stay green through the move; the unsafe-safety suite and lint-unwrap fixtures in `mod tests` must stay green).

**Tests:**
- `shared_and_inline_scanners_agree_on_the_same_source`
  - setup: none (pure functions; both sides are in-process)
  - action: define
    `const SRC: &str = "fn f<'a>(x: &'a str) {\n    unsafe { /* /* nested */ \"}\" */ *p }\n    let s = \"'x\"; let r = r#\"{\"#; // } tail\n}\nfn g<'αβ>() { let _ = \"'// y\"; unsafe { *(&1u8 as *const u8) } }\n";`
    Trim every line first (`SRC.lines().map(str::trim)`). Feed each trimmed line to both `scan_line` (one shared `ScanState`, per-line `Brace` open/close counters) AND `analyze_unsafe_line` (one shared `ScanState::Normal` + `depth`), and build `line_offsets` and `flat` from the same trimmed lines exactly as `lint_unsafe_safety_src` does — an untrimmed line misindexes `classify_unsafe` and yields 1 site, not 2.
  - assert: for EVERY line, `(opens as i32) - (closes as i32)` (from `scan_line`'s `Brace` events; computed as `i32` so a lone `}` line cannot underflow `usize`) equals `depth_after - depth_before` (from `analyze_unsafe_line`) — the SIGNED invariant; the summed signed deltas match (both zero over the whole fixture); both machines end in `ScanState::Normal` with `depth == 0`; and `analyze_unsafe_line` reports exactly 2 `UnsafeSite`s — the real `unsafe` keywords on the 2nd and 5th lines of `SRC`. `analyze_unsafe_line` itself always returns `line: 0` (~line 2957); the test loop assigns `site.line = line_idx` for every returned site, exactly as `lint_unsafe_safety_src` does (~line 3133). Assert that the two sites have `line == 1` and `line == 4` (0-based) — the `"}"` string and the comment text on line 1 contribute no sites
  - command: `cargo test -p xtask --bin xtask shared_and_inline_scanners_agree_on_the_same_source`
  - expected: PASS after this task (before Task 1.2 the test cannot compile — `scan_line_events` does not exist; it is written together with the API in this task, not before)

**Acceptance:**
- `cargo test -p xtask` exits 0 (all tests from Task 1.1 plus the new one).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0.
- `rg -n "raw_string_opener" scripts/xtask/src/` has no hits.
- `rg -c "ScanState::BlockComment" scripts/xtask/src/main.rs` reports 0 matches (no inline machine match arms left in main.rs).
- The four real-tree lint runs match the baseline counts in the Notes (no-deprecated OK / cancel-tokens 7 = 7 / unsafe-safety OK / test-sleep 471 = 471).

- [x] 1.2
