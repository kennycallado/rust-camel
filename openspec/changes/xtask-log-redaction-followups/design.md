# Design: xtask-log-redaction-followups

Single capability: `log-redaction-lint` (xtask dev-tool; no production crates).
ADR-0076 owns the redaction policy; ADR-0054 owns the allowlist sentinel
precedent this design follows.

## Probe evidence (worktree @ 9610fe932)

- **Code block**: `main.rs` 4632–5001 — doc + `LOG_REDACTION_SENSITIVE`
  (4647, 13 names), `LOG_REDACTION_MACROS` (4664),
  `LOG_REDACTION_CAPTURE_PATTERN` (~4670),
  `LOG_REDACTION_VALUE_EXPOSING_METHODS` (~4687), `pub fn
  lint_log_redaction` (4745; loader at 4752–4762; span walk via
  `MacroSpanCollector` at 4801; violation push at 4819, snippet =
  `"{span-first-line}  ({reason})"`), `fn redaction_violation_reason`
  (~4829, both reason strings at 4933/4961), `fn has_redact_call`,
  `fn unquote_string_literal` (4994–5001, single use at 4944). Next item
  after block: `pub fn lint_secrets` (5003).
- **Tests block**: `main.rs` 9833–10360 — `#[cfg(test)] mod
  lint_log_redaction_tests`, 44 `#[test]` fns, own helper
  `tmp_workspace_redaction`, `use super::*;` + `std::fs` + `PathBuf`
  (the `Cow` occurrences are fixture string literals, not imports).
  Next: `mod walk_fail_closed_tests` (10365+).
- **External references**: call site `main.rs:551`
  (`match lint_log_redaction(&workspace_root)`); `walk_fail_closed_tests`
  passes fn-path `lint_log_redaction` into `assert_missing_root_errs!`
  (~10415). No other callers (grep verified).
- **Crate-root deps of the moved code**: `Violation` (2588,
  `{file, line, snippet}` — no rule/reason fields), `is_test_file` (2596,
  private but visible to descendant modules), `MacroSpanCollector`
  (5222 — STAYS at crate root: shared with `lint_secrets` at 5121/5222),
  `std::path::Path` (root import at 26). `Component`, `Regex`, `WalkDir`
  are inline `use`s inside the moved fn and move with it;
  `crate::walk::propagate_walk_errors` is already module-qualified.
- **Sibling pattern**: `mod lint_*;` declarations at `main.rs:1–21`
  (alphabetical); call sites qualified (`lint_cancel_tokens::
  lint_cancel_tokens(&workspace_root)`, main.rs:482); sibling files carry
  `//!` module docs and inline `#[cfg(test)]` mods
  (`lint_cancel_tokens.rs`, `lint_unbounded_wait.rs` verified).
- **Canon spec** quotes the old string in `### Requirement: Call-shape
  redact redemption for identifier references` → scenario "bare redact-named
  ident no longer redeems": `**THEN** it reports a violation ("sensitive
  url/uri/config value not wrapped in a redact_* helper — see ADR-0076")`.
- **lint-ignore precedent** (main.rs:3773–4060): rule-prefixed reasons
  (`ignore:allowlist-stale: …`), sentinel file value
  `IGNORE_ALLOWLIST_SENTINEL_FILE = "<allowlist>"` (3775) for violations
  with no single source line, reverse-check loop over allowlist entries
  (3976+).
- **Allowlist key line**: `MacroSpanCollector` records the
  argument-token span, so the violation line — and thus the allowlist
  key — is the macro's FIRST ARGUMENT-TOKEN line, not the macro opener
  (pinned by existing tests, e.g. main.rs:9949–9953).
- **Docs citing url/uri/config** in log-redaction context: command doc
  `main.rs:124`, fn doc `main.rs:4698` (moves with block), allowlist header
  `allowlist-log-redaction.txt` line 4. CONTEXT.md / CONTEXT-MAP.md /
  docs/**: no citations (grep verified). No production-crate citations.

## Decision 1 — generalized reason strings (quoted)

Reuse the constants-doc term "sensitive value identifier" (covers the
13-name set without listing them; matches the spec's "Sensitive identifier
set" requirement language). The wording mandate is scoped to the two
source violation reasons only — hygiene findings carry rule tags, not
this sentence:

- Site 1 (4933, segment-reference):
  `"sensitive value identifier not wrapped in a redact_* helper — see
  ADR-0076"`
- Site 2 (4961, message-capture):
  `"message captures a sensitive value identifier not wrapped in a
  redact_* helper — see ADR-0076"`

Command doc 124 becomes "tracing/log calls embedding sensitive value
identifiers must pass them through a redact_* helper"; fn doc 4698 becomes
"the full sensitive identifier set (see [`LOG_REDACTION_SENSITIVE`])".
The em-dashes and the ADR-0076 pointer are preserved byte-for-byte.

## Decision 2 — allowlist hygiene detection

**Loader** (inside `lint_log_redaction`, replacing 4752–4762): read
`scripts/xtask/allowlist-log-redaction.txt`. `NotFound` is equivalent to
empty (no entries, no hygiene findings). Any other read error FAILS the
lint (`Err`) with a message naming the path — no `unwrap_or_default`
swallow. Parse each line: trim; skip blank and `#` lines; split at the
LAST colon (`rsplit_once(':')`); require a nonempty workspace-relative
path (checked on the RAW `/`-separated string first — reject empty, `.`,
and `..` segments, since `Path::components` normalizes interior `.` —
then reject root / prefix components via `Path::components`) and a
canonical decimal `usize` line (ASCII digits
only; no leading zeros unless the value is exactly `0`; reject `:01`,
`:+1`, overflow, empty path, empty line). An invalid shape is a
MALFORMED entry. Keys are never normalized into a match: a parsed
entry's key is the trimmed `<path>:<line>` as written, and matching stays
exact-string against the violation key.

**Suppression/consumption**: unchanged at the existing check — the
violation key (`{file_rel}:{line}`, first argument-token line) that
matches an allowlist key suppresses the violation and inserts the key
into a `consumed: HashSet<String>`. A key is consumed by ANY violation
suppressed at that line; such an entry is legitimately redeemed and never
reported stale.

**Hygiene pass** after the walk, emitting findings in allowlist file
order:

- Malformed → `Violation { file: "<allowlist>", line: 0, snippet:
  "log-redaction:allowlist-malformed: <raw>  (expected <relative
  path>:<line>)" }` — snippet starts with the rule tag; sentinel file per
  the ADR-0054 lint-ignore precedent.
- Unconsumed → `Violation { file: <entry path>, line: <entry line>,
  snippet: "log-redaction:allowlist-stale: <raw>  (<cause>)" }` — snippet
  starts with the rule tag. Cause classification via
  `fn allowlist_stale_cause(scanned: &HashMap<String, usize>,
  workspace_root: &Path, path: &str, line: usize) -> String` performs NO
  content reads and follows no symlinks for content: the hygiene pass
  never opens the target. `scanned` is the map the walk already built
  (file_rel → line count for every regular file content it read).
  Existence is established only by `symlink_metadata` (lstat, final
  component) — `Err(NotFound)` → `"target file does not exist"`;
  otherwise, if `scanned` holds the path and (`line == 0` or `line >`
  count) → `"line {line} out of range (file has {count} lines)"`;
  every non-`NotFound` metadata error and every non-scanned target
  (excluded tree, non-regular, unreadable) → the plain
  suppressed-nothing cause `"no unredeemed sensitive-value log call at
  {path}:{line} (fixed, moved, or line drifted)"` — only `Ok(_)` is
  eligible for the out-of-range diagnosis.

**Honest detection statement**: an entry is stale iff no violation was
suppressed by exactly its key during this run. A different violation at
the same key consumes the entry (and is legitimately suppressed); drift
that lands another violating call on the entry's line is therefore NOT
reported as stale. Cause sub-classification is best-effort message
refinement, never a stronger claim. Determinism notes: `:0` parses but
can never match (lines are 1-based) → stale, out-of-range cause; keys
into walk-excluded trees (`tests/`, `scripts/xtask`, `target/`) can never
be consumed → stale; an empty, missing, or comment-only allowlist yields
no entries and no hygiene findings, so the workspace run stays
0 violations.

**Printer** (main.rs:555–561): when a violation's snippet starts with
`log-redaction:allowlist-`, print an allowlist remedy ("remove or update
the entry in scripts/xtask/allowlist-log-redaction.txt") instead of the
unconditional wrap-the-value remedy.

Header refresh (line 4): `# Use sparingly — each entry is an accepted
unredacted sensitive-value log.`

## Decision 3 — module extraction

New `scripts/xtask/src/lint_log_redaction.rs`: `//!` module doc (purpose,
escape hatches, hygiene), then the byte-identical moved block 4632–5001,
then the moved tests 9833–10360 verbatim (sibling-consistent inline
`#[cfg(test)] mod lint_log_redaction_tests`). Imports added after the
module doc: `use std::path::Path;` and
`use crate::{MacroSpanCollector, Violation, is_test_file};` — the only
permitted intra-move edits besides wiring. `MacroSpanCollector` and
`is_test_file` stay at crate root (the collector is shared with
`lint_secrets`); `Component`, `Regex`, `WalkDir` move inside the fn body
as today.

Wiring in `main.rs`:

- add `mod lint_log_redaction;` (alphabetical slot after
  `lint_gate_parity`, before `lint_metric_labels`);
- delete the moved ranges (single blank lines preserved at both seams);
- call site 551 →
  `lint_log_redaction::lint_log_redaction(&workspace_root)`;
- `assert_missing_root_errs!` fn-path argument →
  `lint_log_redaction::lint_log_redaction` (both call sites qualified,
  mirroring siblings).

Public path stability: `pub fn lint_log_redaction` stays `pub`; tests
use `use super::*;` (unchanged resolution inside the new module).

Move evidence at park: `git diff` shows the block unmodified between the
two files apart from the listed wiring lines; test counts before 44 /
after recorded.

## Test plan (fixtures, all in the moved module)

Reason wording, two separate fixtures asserting exactly one violation and
the FULL reason text each: `debug!(%host)` shorthand (site-1 reason) and
`debug!("at {address}")` message capture (site-2 reason). Hygiene
fixtures: valid entry suppresses cleanly; stale no-match on a three-line
clean file with key `:3`; stale missing file; stale out-of-range (`:999`
and `:0` asserted independently); stale excluded target
(`tests/foo.rs:1`); malformed grammar
(`src/lib.rs`, `src/lib.rs:notanumber`, `src/lib.rs:01`,
`src/lib.rs:+1`, `:5`, `src/./lib.rs:5` — interior dot segment,
`src/lib.rs:99999999999999999999999` overflow) asserted independently; a
comment-only allowlist yields no hygiene findings; a directory at the
allowlist path (read failure, non-NotFound) fails the lint. The excluded
target fixture creates `tests/foo.rs` WITH a violating call (file
exists, walk never scans it → generic stale cause). The multiline-key
fixture runs the same UNMARKED multiline macro in two workspaces: an
entry on the opener line yields one source violation + one stale
finding; an entry on the first-argument-line key yields zero — proving
the key line without an inline marker masking it. Existing
`allowlist_file_escapes` stays green (its entry is consumed). Expected
count: 44 pre-existing + 2 reason + 10 hygiene = 56. Gates recorded with
unmasked exit statuses (no failure-swallowing pipes): `cargo check -p
xtask`, full `cargo test -p xtask`, workspace
`cargo xtask lint-log-redaction` exit 0 (status captured into a variable
and reported, never masked by a following command).

## Affected boundaries

xtask crate only (`scripts/xtask/**`) + `openspec/changes/
xtask-log-redaction-followups/**` + allowlist header. No Runtime/DSL/
Component/Service/Language/Function crate changes.
