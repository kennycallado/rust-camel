# Tasks: xtask-log-redaction-followups

Single delivery phase. Work happens in `scripts/xtask/` and the change dir
only. Every task: run `cargo fmt --check --all` and
`cargo clippy -p xtask --all-targets -- -D warnings` in the worktree before
reporting done (fix what you broke; pre-existing breakage is reported, not
fixed). Wrap project commands in `nix develop -c` when `$IN_NIX_SHELL` is
unset. Never mask a command's exit status with a pipe (use `set -o
pipefail` or capture the status directly) — report actual exit codes.

## Task 1.1 — Extract lint_log_redaction into its own module (pure move + wiring)

- **Files**:
  - `scripts/xtask/src/lint_log_redaction.rs` (new)
  - `scripts/xtask/src/main.rs` (modified)
- **Steps**:
  1. Create `scripts/xtask/src/lint_log_redaction.rs` containing: a `//!`
     module doc (purpose: ADR-0076 log-redaction lint; span-bounded
     detection; escape hatches `// allow-log-redaction` and
     `scripts/xtask/allowlist-log-redaction.txt`; hygiene pass per
     design.md Decision 2), then the verbatim content of `main.rs` lines
     4632–5001 (doc comments, `LOG_REDACTION_SENSITIVE`,
     `LOG_REDACTION_MACROS`, `LOG_REDACTION_CAPTURE_PATTERN`,
     `LOG_REDACTION_VALUE_EXPOSING_METHODS`, `pub fn lint_log_redaction`,
     `fn redaction_violation_reason`, `fn has_redact_call`, `fn
     unquote_string_literal`).
  2. Append the verbatim content of `main.rs` lines 9833–10360 (`#[cfg(test)]`
     + the `mod lint_log_redaction_tests` block, 44 tests) to the new file.
     Preserve the moved tests VERBATIM: keep every existing `.unwrap()` /
     `.expect()` and the existing glob imports exactly as they are (they
     live in `#[cfg(test)]` and are exempt from `lint-unwrap`; do not
     "fix" them during the move). Add no new unwraps/expects to production
     code.
  3. Add after the module doc, before the moved items:
     `use std::path::Path;` and
     `use crate::{MacroSpanCollector, Violation, is_test_file};`.
     `MacroSpanCollector` (main.rs:5222) and `is_test_file` (main.rs:2596)
     STAY at crate root — the collector is shared with `lint_secrets`
     (main.rs:5121); do not move them and do not duplicate them. The moved
     fn's inline `use std::path::Component;`/`use regex::Regex;`/`use
     walkdir::WalkDir;` lines move with the fn body unchanged. If
     compilation shows the moved tests reference any other crate-root item,
     import it explicitly in the module and note it in the report; do NOT
     redefine anything.
  4. In `main.rs`: delete lines 4632–5001 and 9833–10360. First seam:
     RETAIN lines 4616–4631 verbatim — they are `lint_secrets`' doc
     comment, currently contiguous with (textually merged into) the
     redaction doc block; after the deletion they must attach directly to
     `pub fn lint_secrets` (delete the blank line that follows the removed
     range). Do NOT delete or move the retained doc. Second seam: delete
     the blank line so exactly one blank line separates the preceding test
     mod's closing brace from the `/// Regression tests for mission 440`
     doc comment.
  5. In `main.rs`: insert `mod lint_log_redaction;` in the mod block between
     `mod lint_gate_parity;` and `mod lint_metric_labels;` (alphabetical).
  6. In `main.rs:551`: change `match lint_log_redaction(&workspace_root) {`
     to `match lint_log_redaction::lint_log_redaction(&workspace_root) {`.
  7. In `main.rs` inside `mod walk_fail_closed_tests` (~line 10415
     pre-move; the `assert_missing_root_errs!` invocation): change the bare
     fn-path argument `lint_log_redaction,` to
     `lint_log_redaction::lint_log_redaction,`.
- **Tests** (all existing — the move must not change behavior):
  - command: `set -o pipefail; cargo test -p xtask lint_log_redaction_tests`
  - expected: all 44 tests pass (count before move: 44 — record the actual
    count from the run's summary line).
  - move-integrity check A (run from the worktree root):
    `rg -c 'pub fn lint_log_redaction' scripts/xtask/src/main.rs`
    expected: NO match — rg exits **1** here and that exit is the expected
    outcome (not a failure); report it as "0 occurrences (rg exit 1)".
  - move-integrity check B:
    `rg -c 'pub fn lint_log_redaction' scripts/xtask/src/lint_log_redaction.rs`
    prints `1`.
  - byte-comparison of the move (run from the worktree root): extract both
    ranges from the base commit and diff against the new file tail —
    `git show 9610fe932:scripts/xtask/src/main.rs | sed -n '4632,5001p' >
    /tmp/m788_code.txt && git show 9610fe932:scripts/xtask/src/main.rs |
    sed -n '9833,10360p' > /tmp/m788_tests.txt && diff
    <({ cat /tmp/m788_code.txt; echo; cat /tmp/m788_tests.txt; }) <(sed -n
    '/^\/\/\/ Sensitive value identifiers/,$p'
    scripts/xtask/src/lint_log_redaction.rs)`
    expected: EMPTY diff (exit 0) — the expected byte stream includes the
    blank separator line between the two ranges.
  - plan-conformance diff:
    `git diff 9610fe932 -- scripts/xtask/src/main.rs` (plain
    `git diff main.rs` is not a valid invocation — it exits 128).
  - command: `cargo xtask lint-log-redaction` (run from the worktree root);
    record its actual exit status.
  - expected: prints `lint-log-redaction: OK (0 violations)`, exit 0.
  - command: `set -o pipefail; cargo check -p xtask 2>&1 | tail -3`
  - expected: `Finished` line, exit 0 (pipefail on).
- **Acceptance**:
  - All commands show the expected output with actual exit statuses
    recorded — including the two expected-no-match `rg` checks (rg exit 1
    is the EXPECTED outcome there, reported as such, not a failure).
  - `git diff 9610fe932 -- scripts/xtask/src/main.rs` shows only: the two
    deletions, the `mod` line, the
    two call-site qualifications. The new file differs from the moved
    ranges only by the module doc + the two `use` lines.
  - `cargo fmt --check --all` and `cargo clippy -p xtask --all-targets --
    -D warnings` exit 0.
- [x] 1.1

## Task 1.2 — Generalize the violation-reason wording (two fixtures)

- **Files**:
  - `scripts/xtask/src/lint_log_redaction.rs` (modified)
  - `scripts/xtask/src/main.rs` (modified — command doc only)
- **Steps**:
  1. In `lint_log_redaction.rs` (`fn redaction_violation_reason`), replace
     site 1 exactly:
     `"sensitive url/uri/config value not wrapped in a redact_* helper — see ADR-0076"`
     →
     `"sensitive value identifier not wrapped in a redact_* helper — see ADR-0076"`.
  2. Replace site 2 exactly:
     `"message captures a url/uri/config value not wrapped in a redact_* helper — see ADR-0076"`
     →
     `"message captures a sensitive value identifier not wrapped in a redact_* helper — see ADR-0076"`.
     Preserve the em-dashes byte-for-byte.
  3. In the moved `lint_log_redaction` fn doc (was main.rs:4698): replace
     the fragment "the url/uri/config set plus the
     network-locator names `endpoint`, `address`, `host`, `remote`" with
     the design-mandated fragment byte-for-byte:
     "the full sensitive identifier set (see [`LOG_REDACTION_SENSITIVE`])"
     (design.md Decision 1).
  4. In `main.rs` command doc (lines 124–125, `Commands::LintLogRedaction`):
     replace the two doc lines
     `/// tracing/log calls embedding url/uri/config values must pass them`
     `/// through a \`redact*\` helper. Exits non-zero on violations.`
     with EXACTLY the following lines (copy the content BETWEEN the fence
     markers, not the backticks; the leading four spaces are the doc
     comment's existing indentation):

     ```
         /// tracing/log calls embedding sensitive value identifiers must pass them
         /// through a `redact_*` helper. Exits non-zero on violations.
     ```

     (the design.md Decision 1 sentence, keeping the file's doc-line
     wrapping, backtick style, and trailing sentence).
- **Tests** (two separate fixtures, in `mod lint_log_redaction_tests`,
  using the existing `tmp_workspace_redaction` helper):
  - name: `generalized_reason_string_in_violation`
  - setup: one file `src/lib.rs` containing
    `fn f(host: &str) { tracing::debug!(%host, "req"); }` (shorthand
    segment form; no marker, no allowlist file).
  - action: call `lint_log_redaction(&ws)`; inspect `violations`.
  - assert: exactly 1 violation and `violations[0].snippet` contains the
    FULL site-1 reason `"sensitive value identifier not wrapped in a
    redact_* helper — see ADR-0076"`.
  - command: `set -o pipefail; cargo test -p xtask
    generalized_reason_string_in_violation`
  - expected: FAILS before steps 1–2 (old wording), PASSES after.
  - name: `generalized_reason_string_in_message_capture`
  - setup: one file `src/lib.rs` containing
    `fn f(address: &str) { tracing::debug!("at {address}"); }` (message
    capture form, implicit capture — no binding segment; no marker, no
    allowlist file).
  - action: call `lint_log_redaction(&ws)`; inspect `violations`.
  - assert: exactly 1 violation and the snippet contains the FULL site-2
    reason `"message captures a sensitive value identifier not wrapped in
    a redact_* helper — see ADR-0076"`.
  - command: `set -o pipefail; cargo test -p xtask
    generalized_reason_string_in_message_capture`
  - expected: FAILS before steps 1–2, PASSES after.
  - regression sweep: `set -o pipefail; cargo test -p xtask
    lint_log_redaction_tests` — all 44 prior tests plus the 2 new ones
    pass; if any existing test asserted the old exact string, update that
    assertion to the new wording and name it in the report (search first
    with `rg -n 'url/uri/config' scripts/xtask/src/`).
- **Acceptance**:
  - `rg -n 'url/uri/config' scripts/xtask/src/main.rs
    scripts/xtask/src/lint_log_redaction.rs` returns no matches.
  - Full module suite green (46 tests at this point); fmt/clippy clean;
    exit statuses recorded.
- [x] 1.2

## Task 1.3 — Allowlist hygiene detection + header refresh

- **Files**:
  - `scripts/xtask/src/lint_log_redaction.rs` (modified)
  - `scripts/xtask/src/main.rs` (modified — printer remedy branch only)
  - `scripts/xtask/allowlist-log-redaction.txt` (modified — comment line only)
- **Steps**:
  1. Loader (in `lint_log_redaction`, replacing the current
     `unwrap_or_default` block): read the allowlist file; on
     `std::io::ErrorKind::NotFound` use an empty entry list; on any OTHER
     error return `Err` from the lint with a message naming the allowlist
     path (e.g. `format!("Cannot read {}: {e}", allowlist_path.display())`).
  2. Parse each trimmed, non-blank, non-`#` line into
     `(String raw, Option<(String path, usize line)>)`: split with
     `rsplit_once(':')`; validate the path part FIRST on the raw
     `/`-separated string — reject an empty path and reject any segment
     that is empty, `.`, or `..` (`Path::components` normalizes interior
     `.`, so the raw check must come first) — then reject
     `RootDir`/`Prefix` components via
     `std::path::Path::new(p).components()`; validate the
     line part as canonical decimal: nonempty, all ASCII digits, no
     leading zero unless the whole value is `"0"`, then
     `line.parse::<usize>()` (parse failure ⇒ malformed, catching
     overflow). Any failure ⇒ `None` (malformed entry). Build
     `allowlist: HashSet<String>` from the valid keys (exact
     `format!("{path}:{line}")`, never normalized) so suppression behavior
     is unchanged.
  3. Track consumption: at the existing suppression check
     (`if allowlist.contains(&key) { continue; }`), insert `key` into a
     `consumed: HashSet<String>` first (the key is built from the macro's
     first argument-token line — that logic is unchanged). A key consumed
     by ANY violation at that line redeems its entry. Also record scanned
     files for cause diagnosis: where the walk loop reads a file's content,
     insert `(file_rel, content.lines().count())` into
     `scanned: std::collections::HashMap<String, usize>` ONLY when
     `entry.file_type().is_file()` is true (the existing content read and
     the rest of the scan stay untouched — this guard applies to the map
     insertion alone).
  4. After the file-walk loop, before `Ok(violations)`, add the hygiene
     pass iterating `entries` in file order: `key == None` → push
     `Violation { file: crate::IGNORE_ALLOWLIST_SENTINEL_FILE.to_string(),
     line: 0, snippet:
     format!("log-redaction:allowlist-malformed: {raw}  (expected
     <relative path>:<line>)") }` — reuse the existing crate-root const
     (main.rs:3775, the lint-ignore precedent); do NOT inline a fresh
     `"<allowlist>"` literal; valid key not in `consumed` → push
     `Violation { file: path.clone(), line, snippet: format!(
     "log-redaction:allowlist-stale: {raw}  ({cause})") }` where cause is
     `allowlist_stale_cause(&scanned, workspace_root, &path, line)`.
  5. Add the helper `fn allowlist_stale_cause(scanned:
     &std::collections::HashMap<String, usize>, workspace_root: &Path,
     path: &str, line: usize) -> String`. It performs NO content reads and
     never opens the target, with the metadata arms EXPLICIT and
     exhaustive: `match std::fs::symlink_metadata(workspace_root.join(path))`
     — `Err(e) if e.kind() == ErrorKind::NotFound` → return
     `"target file does not exist"`; `Err(_)` (any non-NotFound error) →
     return the generic cause DIRECTLY (such an entry is never eligible
     for the out-of-range diagnosis, even if `scanned` holds the path);
     `Ok(_)` → if `scanned` holds `path` and
     (`line == 0 || line > count`) → return
     `format!("line {line} out of range (file has {count} lines)")`;
     otherwise (target not scanned — excluded tree, non-regular,
     unreadable) → return
     `format!("no unredeemed sensitive-value log call at {path}:{line}
     (fixed, moved, or line drifted)")`.
  6. In `main.rs` printer (~555–561): change the remedy line so that when
     `v.snippet.starts_with("log-redaction:allowlist-")` it prints
     `"    remedy: remove or update the entry in
     scripts/xtask/allowlist-log-redaction.txt"` instead of the
     wrap-the-value remedy; keep the existing remedy for all other
     violations.
  7. Refresh `allowlist-log-redaction.txt` line 4 to:
     `# Use sparingly — each entry is an accepted unredacted sensitive-value log.`
     (replace the "unredacted url/uri/config log" wording; keep the
     em-dash; do not touch the other comment lines).
- **Tests** (new, in `mod lint_log_redaction_tests`, using
  `tmp_workspace_redaction`; allowlist file at
  `ws/scripts/xtask/allowlist-log-redaction.txt` — create parent dirs;
  one `#[test]` per bullet):
  - `allowlist_valid_entry_suppresses_cleanly` — setup: `src/lib.rs` with
    one violating call at a known line N; entry `<rel>:N`. assert:
    `violations.is_empty()` (suppressed AND not stale).
  - `allowlist_stale_entry_no_violation_at_key` — setup: `src/lib.rs`
    containing a clean three-line fn (no log call); entry `src/lib.rs:3`.
    assert: exactly 1 violation; `file == "src/lib.rs"`, `line == 3`;
    snippet starts with `"log-redaction:allowlist-stale:"` and contains
    `"no unredeemed sensitive-value log call"`.
  - `allowlist_stale_missing_file` — setup: no `src/gone.rs`; entry
    `src/gone.rs:5`. assert: 1 violation; snippet contains
    `"log-redaction:allowlist-stale:"` and `"target file does not exist"`;
    `file == "src/gone.rs"`, `line == 5`.
  - `allowlist_stale_line_out_of_range` — setup: `src/lib.rs` with 10
    lines; entries `src/lib.rs:999` then `src/lib.rs:0` (that file order).
    assert: exactly 2 violations, asserted INDIVIDUALLY in allowlist file
    order — `violations[0].line == 999` and `violations[1].line == 0`,
    each snippet contains
    `"log-redaction:allowlist-stale:"` and `"out of range"`.
  - `allowlist_stale_excluded_target` — setup: `tests/foo.rs` EXISTS and
    contains one violating call (`tmp_workspace_redaction` writes it;
    `tests/` is walk-excluded so it is never scanned); entry
    `tests/foo.rs:1`. assert: 1 violation; snippet contains
    `"log-redaction:allowlist-stale:"` and the GENERIC cause
    `"no unredeemed sensitive-value log call"` (file exists, so the
    missing-file cause must NOT fire; the target was never read, so no
    out-of-range diagnosis is available).
  - `allowlist_multiline_key_is_first_argument_line` — setup: TWO temp
    workspaces (build each with `tmp_workspace_redaction` + a written
    allowlist file, the pattern of `allowlist_file_escapes`), each with
    the SAME unmarked multiline macro in `crates/foo/src/lib.rs`, body
    exactly
    `"fn f(url: &str) {\n    tracing::debug!(\n        url = url,\n        \"req\"\n    );\n}\n"`
    (opener = line 2, first argument-token line = 3 — the line the
    violation reports; shape per main.rs:9949–9962). Workspace A's
    allowlist entry: `crates/foo/src/lib.rs:2` (opener). Workspace B's:
    `crates/foo/src/lib.rs:3`. assert: workspace A yields exactly 2
    violations (1 source violation + 1 stale finding for the unconsumed
    opener-line entry); workspace B yields 0 violations (entry consumed).
    This pins the key line without an inline marker masking the
    distinction.
  - `allowlist_malformed_entries_reported` — setup: entries in this file
    order: `src/lib.rs`, `src/lib.rs:notanumber`, `src/lib.rs:01`,
    `src/lib.rs:+1`, `:5`, `src/./lib.rs:5`,
    `src/lib.rs:99999999999999999999999` (no valid
    entries needed; workspace may be empty of violations). assert:
    exactly 7 violations, asserted INDIVIDUALLY in file order (each
    `violations[i]` corresponds to the i-th raw entry), each
    `file == "<allowlist>"`, `line == 0`,
    snippet starts with `"log-redaction:allowlist-malformed:"`.
  - `allowlist_valid_entry_among_malformed_ones` — setup: one violating
    call at line N with entry `<rel>:N` plus two malformed entries. assert:
    the call is suppressed, exactly 2 malformed violations reported (valid
    entry not stale, malformed not suppressing).
  - `empty_allowlist_no_hygiene_violations` — setup: one violating call;
    run TWICE — once with a comment-only allowlist file, once with a
    ZERO-LENGTH (0-byte) allowlist file. assert in both runs: exactly 1
    violation (the real call), no `"log-redaction:allowlist-"` text in
    any snippet. (The MISSING-file case stays covered by every
    pre-existing fixture that omits the file — loader step 1:
    NotFound → empty; no new test.)
  - `unreadable_allowlist_fails_the_lint` — setup: create
    `scripts/xtask/allowlist-log-redaction.txt` as a DIRECTORY
    (`std::fs::create_dir_all`), one violating call file present. assert:
    `lint_log_redaction(&ws)` returns `Err` and the message contains
    `"allowlist-log-redaction.txt"` (non-NotFound read failure fails the
    lint).
  - Missing-file CLEANLINESS (zero-length or missing allowlist) is covered
    by every pre-existing fixture that omits the allowlist file (loader
    step 1: NotFound → empty); no new test.
  - command for all: `set -o pipefail; cargo test -p xtask
    lint_log_redaction_tests`
  - expected: 44 (pre-existing) + 2 (Task 1.2) + 10 (new) = 56 tests pass;
    `allowlist_file_escapes` stays green (its entry is consumed → not
    stale).
- **Acceptance**:
  - Full module suite green with the exact count 56 recorded in the report.
  - `cargo xtask lint-log-redaction` still prints OK (0 violations) with
    exit 0 — the real allowlist file is comment-only.
  - `rg -n 'url/uri/config' scripts/xtask/allowlist-log-redaction.txt`
    returns no matches.
  - fmt/clippy clean; exit statuses recorded.
- [x] 1.3

## Task 1.4 — Workspace evidence run

- **Files**: none (verification only; evidence goes into the mission park
  report, not repo files)
- **Steps**:
  1. `set -o pipefail; cargo check -p xtask` — record exit status.
  2. `set -o pipefail; cargo test -p xtask` — full crate suite (lib + bin
     targets); record the per-target summary lines and exit status.
  3. `cargo xtask lint-log-redaction` — real workspace run from the
     worktree root; capture the status into a variable and report THAT
     (`rc=$?` immediately after the command, then `echo "lint rc=$rc"`),
     never the status of a following command.
  4. Separately prove the 0-violations result is NOT allowlist-masked:
     `rg -v '^\s*(#|$)' scripts/xtask/allowlist-log-redaction.txt`
     expected: no matches (rg exit 1 = zero active entries; report the
     exit as the expected outcome). A consumed entry can also produce
     exit 0, so this check is independent of step 3.
  5. `nix develop -c openspec validate xtask-log-redaction-followups
     --type change --json` — expected valid, no issues (the proposal's
     validation gate).
  6. Record: redaction module test count, total crate test count, lint
     stdout line + rc, allowlist active-entry count, and the
     base-relative changed-file list:
     `git diff --name-only 9610fe932..HEAD` — expected to contain ONLY:
     `scripts/xtask/src/main.rs`,
     `scripts/xtask/src/lint_log_redaction.rs`,
     `scripts/xtask/allowlist-log-redaction.txt`, and files under
     `openspec/changes/xtask-log-redaction-followups/`. Any other path is
     a finding to report, not to fix silently.
- **Tests**:
  - command: `set -o pipefail; cargo test -p xtask`
  - expected: all test targets pass; redaction module tests = 56.
  - command: `cargo xtask lint-log-redaction` with `rc=$?` captured
    immediately and reported
  - expected: `lint-log-redaction: OK (0 violations)` and captured `rc=0`.
  - command: `nix develop -c openspec validate
    xtask-log-redaction-followups --type change --json`
  - expected: `"valid": true`, empty issues.
- **Acceptance**:
  - All commands exit 0 with the expected output EXCEPT the two
    intentional no-match `rg` checks (expected exit 1 — reported as such,
    not treated as failures); counts and exit statuses recorded.
  - `git status --short` inside the worktree shows no unstaged surprise
    files (only expected modifications).
  - The base-relative diff contains only the planned files (step 6 list).
- [x] 1.4
