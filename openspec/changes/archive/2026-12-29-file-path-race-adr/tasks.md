# Tasks: file-path-race-adr

## Decision record

### Task 1.1: Write ADR-0109 (file-path race accepted residual)

**Files:**
- `docs/adr/0109-file-path-race-accepted-residual.md` (new)

**Steps:**
1. Write the new ADR at `docs/adr/0109-file-path-race-accepted-residual.md` using the ADR-0108 header format. Header bullets:
   - `Date: 2026-12-29`
   - `Status: Proposed (2026-12-29). Flips to Accepted on owner or master merge to main.`
   - `Source: bd rc-ih9so, GitHub AI Scan alert #11 (low, CWE-367), e_opus ruling 2026-12-28 item 9, OpenSpec change file-path-race-adr.`
   - `Extends: ADR-0078 (does not supersede)`
   - `Amends: none`
   - `Cross-refs: [ADR-0078](0078-security-accepted-residual-limitations.md), [ADR-0032](0032-exchange-data-trust-boundary.md)`
   - `Governance mapping:` one sentence stating that the record cites `AGENTS.md ## DOCS GOVERNANCE` and ADR-0078 (accepted risks are decisions) instead of ADR-0076, because ADR-0076 is URL redaction and the mission wording misnames it.
2. Write `## Context` naming alert #11, ruling item 9, and the settled escapes `rc-0ks57` (producer nearest-existing-ancestor confinement) and `rc-74n5d` (consumer `O_NOFOLLOW` active open and strict move-target validation).
3. Write `## Decision` with four numbered subsections matching design.md:
   - (1) residual concurrent-symlink race for producer writes (Override/TryRename temp-create plus atomic rename; Fail/Append/done-file direct opens), consumer active-file open (scan to open and the same window before the delete, read-lock rename, or move source rename), and consumer move target (`validate_move_target` before and after `create_dir_all` in `prepare_move_target`; post-validation to rename in `finalize_locked_file`); post-create re-verification rejects a symlink present at check time, but a symlink swapped in after the check and before open/temp-create/rename can still send a file write, active-file open, or rename outside the base; directories created during the race may remain; on Unix, the last path component stays protected by `O_NOFOLLOW` for Fail, Append, and done-file opens, the atomic-write temp open, and the consumer active-file open, while non-Unix falls back to a plain open;
   - (2) threat model: ADR-0109 classifies a local writer inside the configured base as trusted operator configuration, consistent with the ADR-0032 principle; ADR-0032 itself classifies exchange data, not filesystem authors; the untrusted input is route and message data (`CamelFileName`, `doneFileName` substitution);
   - (3) accepted residual rationale and residual exposure (file content or a consumed file can end up outside the base);
   - (4) clean-up path: descriptor-relative confinement (`openat2` `RESOLVE_BENEATH` / `cap-std`) tracked as P4 `rc-5izks`; deployments that cannot keep untrusted parties from creating symlinks or directories inside a configured base need `rc-5izks`; this ADR adds no mitigation and reopens no decision.
4. Write `## Consequences` with the operator requirement (no untrusted party may create symlinks or directories inside a configured base, covering shared inboxes and SFTP drops), that no mitigation work follows, and that reopening requires a superseding ADR.
5. Apply the ste-writing rules to the prose: split sentences over 20 words, replace semicolons with periods, expand contractions, use active voice, avoid banned verbs (`leverage`, `utilize`, `facilitate`, `ensure`, `prior to`), avoid marketing adjectives and em-dashes.

**Tests:**

These are command-based document assertions. Do not add Rust tests.

- `adr_file_exists`: setup: worktree at `/home/shared/rust-camel-worktrees/file-path-race-adr`. action: `test -f docs/adr/0109-file-path-race-accepted-residual.md && head -1 docs/adr/0109-file-path-race-accepted-residual.md | grep -q '^# ADR-0109: '`. assert: file exists and its first line starts with `# ADR-0109: `. expected: fail before the task, pass after.
- `adr_sections_present`: setup: ADR file written. action: `grep -cE '^## (Context|Decision|Consequences)$' docs/adr/0109-file-path-race-accepted-residual.md`. assert: count is 3. command: `grep -cE '^## (Context|Decision|Consequences)$' docs/adr/0109-file-path-race-accepted-residual.md`. expected: 3.
- `adr_required_refs`: setup: ADR file written. action: grep for required tokens. assert: all twelve tokens appear. command: `for t in rc-ih9so rc-0ks57 rc-74n5d rc-5izks ADR-0078 ADR-0032 ADR-0076 'DOCS GOVERNANCE' 0078-security-accepted-residual-limitations.md 0032-exchange-data-trust-boundary.md openat2 cap-std; do grep -q "$t" docs/adr/0109-file-path-race-accepted-residual.md || exit 1; done`. expected: exit 0.
- `adr_no_mitigation_claim`: setup: ADR file written. action: grep for both phrases. assert: `adds no mitigation` and `reopens no decision` appear in Decision or Consequences. command: `grep -q 'adds no mitigation' docs/adr/0109-file-path-race-accepted-residual.md && grep -q 'reopens no decision' docs/adr/0109-file-path-race-accepted-residual.md`. expected: exit 0.
- `adr_ste_banned_words`: setup: ADR file written. action: `grep -inE '\b(leverage|utilize|facilitate|ensure|prior to|seamless|robust|powerful)\b|—' docs/adr/0109-file-path-race-accepted-residual.md`. assert: zero matches. command: the grep exits 1. expected: exit 1.
- `adr_doc_links`: setup: ADR file written. action: `cargo xtask lint-doc-links`. assert: exit 0. command: `cargo xtask lint-doc-links`. expected: exit 0.

**Acceptance:**
- `docs/adr/0109-file-path-race-accepted-residual.md` exists with the required header bullets, `## Context`, `## Decision`, and `## Consequences`.
- All required identifiers from `adr_required_refs` appear.
- `cargo xtask lint-doc-links` exits 0.
- No file outside `docs/adr/0109-file-path-race-accepted-residual.md` changes in this task.

- [x] 1.1

### Task 1.2: Add ADR-0078 cross-reference and camel-file CONTEXT pointer

**Files:**
- `docs/adr/0078-security-accepted-residual-limitations.md` (modified)
- `crates/components/camel-file/CONTEXT.md` (modified)

**Steps:**
1. In `docs/adr/0078-security-accepted-residual-limitations.md`, add one header bullet after the existing `- Companion:` bullet:
   `- Extended by: [ADR-0109](0109-file-path-race-accepted-residual.md)`
   Do not change the `## Decision` numbered list or the "All five items below" text.
2. In `crates/components/camel-file/CONTEXT.md`, add one new continuation line after line 36 (`  (canonicalized normally).`) of the producer `fileExist` bullet:
   `  See ADR-0109 for the accepted-residual record.`
   Add no other text and no consumer pointer. Do not touch any other line.
3. Run `cargo xtask lint-context-citations` and `cargo xtask lint-doc-links`. Fix any citation or link error without editing unrelated content.

**Tests:**

These are command-based document assertions. Do not add Rust tests.

- `adr_0078_extended_by_bullet`: setup: ADR-0078 modified. action: scan the header before `## Context`. assert: exactly one matching `Extended by` bullet above `## Context`. command: `awk '/^- Extended by: \[ADR-0109\]\(0109-file-path-race-accepted-residual\.md\)$/{f++} /^## Context$/{seen=1; exit} END{exit !(seen && f==1)}' docs/adr/0078-security-accepted-residual-limitations.md`. expected: exit 0.
- `adr_0078_five_items_intact`: setup: ADR-0078 modified. action: `grep -c 'All five items below' docs/adr/0078-security-accepted-residual-limitations.md`. assert: count is 1, and the numbered list still has items 1 to 5. command: `grep -c 'All five items below' docs/adr/0078-security-accepted-residual-limitations.md` and `grep -cE '^[1-5]\. ' docs/adr/0078-security-accepted-residual-limitations.md`. expected: outputs 1 and 5.
- `context_adr_pointer`: setup: CONTEXT.md modified. action: `grep -c 'ADR-0109' crates/components/camel-file/CONTEXT.md` and `git diff HEAD --numstat -- crates/components/camel-file/CONTEXT.md`. assert: grep count is 1; numstat is `1 0 crates/components/camel-file/CONTEXT.md` (one added line, zero removed). command: `grep -c 'ADR-0109' crates/components/camel-file/CONTEXT.md; git diff HEAD --numstat -- crates/components/camel-file/CONTEXT.md`. expected: `1` and `1	0	crates/components/camel-file/CONTEXT.md`.
- `context_citations`: setup: CONTEXT.md modified. action: `cargo xtask lint-context-citations`. assert: exit 0. command: `cargo xtask lint-context-citations`. expected: exit 0.
- `doc_links`: setup: both files modified. action: `cargo xtask lint-doc-links`. assert: exit 0. command: `cargo xtask lint-doc-links`. expected: exit 0.
- `scope_single_crate`: setup: Task 1.1 and 1.2 edits in the worktree. action: `git status --porcelain`. assert: only `docs/adr/0109-file-path-race-accepted-residual.md`, `docs/adr/0078-security-accepted-residual-limitations.md`, `crates/components/camel-file/CONTEXT.md`, and paths under `openspec/changes/file-path-race-adr/` appear. command: `git status --porcelain | sed 's/^...//' | grep -vE '^(docs/adr/0109-file-path-race-accepted-residual\.md|docs/adr/0078-security-accepted-residual-limitations\.md|crates/components/camel-file/CONTEXT\.md|openspec/changes/file-path-race-adr/)'`. expected: empty output (grep exits 1 when no unexpected path exists).

**Acceptance:**
- ADR-0078 has exactly one `Extended by` header bullet pointing to ADR-0109; its `## Decision` numbered items are unchanged.
- `crates/components/camel-file/CONTEXT.md` has a one-line ADR-0109 pointer; no other paragraph changes.
- `cargo xtask lint-context-citations` and `cargo xtask lint-doc-links` exit 0.
- No file outside the two listed and the change dir changes in this task.

- [x] 1.2

### Task 1.3: Run the mission gates and record N/A entries

**Files:**
- No repository file change. Report command output and exit codes to the conductor.

**Steps:**
1. Run from `/home/shared/rust-camel-worktrees/file-path-race-adr` with `CARGO_TARGET_DIR=/home/shared/tmp/file-path-race-adr/target` and `TMPDIR=/home/shared/tmp`. When `$IN_NIX_SHELL` is unset, wrap every `openspec`, `cargo`, `mdbook`, and `gates-local.sh` command in `nix develop -c`:
   - `openspec validate file-path-race-adr --type change --strict --json`
   - `openspec validate file-path-race-adr --type change --json`
   - `cargo xtask lint-doc-links`
   - `cargo xtask lint-context-citations`
   - `cargo xtask lint-ignore`
   - `cd docs && mdbook test`
2. Check disk free on `/home/shared` against the 15 GiB floor before workspace clippy. Run the local sweep in the foreground or as a transient `systemd-run --user --unit=gates-file-path-race-adr --collect` unit polled to exit inside the same turn: `bash scripts/gates-local.sh`. Record the real exit code of every gate it runs. `CONTEXT.md` sits inside the `camel-component-file` crate, so record its lane (`cargo test -p camel-component-file`) as run. Limit N/A entries to the registry default skips (`lint-commits`, `doc-guide-test` covered by the separate mdbook test, `cargo-audit`, `audit`, `lint-bridge-releases`), docker lanes (none for camel-file), and standalone cargo build/test outside the sweep. Note that the two `durable=true` lib tests skip on ntfs3 when `TMPDIR=/home/shared/tmp`.
3. Verify no Rust source, `Cargo.toml`, `.github`, `.opencode`, `flake.*`, canonical spec, or archive file changed: `git status --porcelain` and `git diff --name-only cc5d5ba47`.
4. Report to the conductor: the full exit-code table, the N/A list as limited above, disk free on `/home/shared`, and any failure with exact output.

**Tests:**

- `openspec_validate_strict`: setup: proposal.md, design.md, tasks.md, `.openspec.yaml` with `skip_specs: true`. action: `openspec validate file-path-race-adr --type change --strict --json`. assert: exit 0, `"valid": true`, INFO message about `skip_specs`. command: `openspec validate file-path-race-adr --type change --strict --json`. expected: exit 0.
- `openspec_validate_default`: setup: same. action: `openspec validate file-path-race-adr --type change --json`. assert: exit 0, `"valid": true`. command: `openspec validate file-path-race-adr --type change --json`. expected: exit 0.
- `lint_doc_links`: setup: ADR-0109, ADR-0078, CONTEXT.md written. action: `cargo xtask lint-doc-links`. assert: exit 0. command: `cargo xtask lint-doc-links`. expected: exit 0.
- `lint_context_citations`: setup: same. action: `cargo xtask lint-context-citations`. assert: exit 0. command: `cargo xtask lint-context-citations`. expected: exit 0.
- `lint_ignore`: setup: same. action: `cargo xtask lint-ignore`. assert: exit 0. command: `cargo xtask lint-ignore`. expected: exit 0.
- `mdbook_test`: setup: `docs/**` changed (ADR files under `docs/adr`). action: `cd docs && mdbook test`. assert: exit 0. command: `cd docs && mdbook test`. expected: exit 0.
- `gates_local_sweep`: setup: all edits done. action: `bash scripts/gates-local.sh`. assert: exit 0; record every gate exit code and the `camel-component-file` lane result as run. command: `bash scripts/gates-local.sh`. expected: exit 0.
- `disk_floor`: setup: before workspace clippy. action: `df -B1G --output=avail /home/shared`. assert: available space is at least 15 GiB. command: `df -B1G --output=avail /home/shared | tail -1`. expected: value >= 15.
- `scope_check`: setup: all edits done. action: `git status --porcelain` and `git diff --name-only cc5d5ba47`. assert: only `docs/adr/0109-file-path-race-accepted-residual.md`, `docs/adr/0078-security-accepted-residual-limitations.md`, `crates/components/camel-file/CONTEXT.md`, and files under `openspec/changes/file-path-race-adr/` appear. command: `git status --porcelain | sed 's/^...//'` and `git diff --name-only cc5d5ba47`. expected: exact allowed list, no unexpected path.

**Acceptance:**
- `openspec validate file-path-race-adr --type change --strict --json` and `--json` exit 0 with `skip_specs` INFO.
- All listed commands (`openspec validate` strict and default, `lint-doc-links`, `lint-context-citations`, `lint-ignore`, `mdbook test`, `scripts/gates-local.sh`) exit 0, or any failure is reported with exact output and cause.
- Scope check shows only the allowed files.
- The `camel-component-file` lane result is recorded as run (the `CONTEXT.md` edit triggers the crate lane).
- The N/A list is limited to the registry default skips (`lint-commits`, `doc-guide-test` covered by the separate mdbook test, `cargo-audit`, `audit`, `lint-bridge-releases`), docker lanes (none for camel-file), and standalone cargo build/test outside the sweep. Every other registry gate records its real exit code.

- [x] 1.3

### Task 1.4: Commit the change (conductor, after holistic review)

**Files:**
- All allowed change files committed on `feature/file-path-race-adr`.

**Steps:**
1. After the holistic review passes and `.review.json` is written inside `openspec/changes/file-path-race-adr/`, re-run the `scope_check` from Task 1.3 (`git status --porcelain`). Stage and commit from `/home/shared/rust-camel-worktrees/file-path-race-adr`:
   `git add -A && git commit -m "docs(adr): record file-path race residual" -m "Bd: rc-ih9so"`.
2. Confirm `git status --porcelain` is empty and `git log -1 --format=%B` has the subject plus the `Bd: rc-ih9so` trailer. Optionally run `cargo xtask changelog --check --from cc5d5ba47 --to HEAD`.
3. Confirm the commit contains only the allowed paths: `git diff --name-only cc5d5ba47..HEAD`. Do not merge, push, tag, archive, or close bd.

**Tests:**

- `commit_subject_and_trailer`: setup: holistic review passed, `.review.json` written. action: `git log -1 --format=%B`. assert: first line is `docs(adr): record file-path race residual` and the body contains `Bd: rc-ih9so`. command: `git log -1 --format=%B`. expected: exact subject plus trailer.
- `commit_scope_clean`: setup: commit made. action: `git status --porcelain` and `git diff --name-only cc5d5ba47..HEAD`. assert: porcelain is empty; the diff contains only the allowed files. command: `git status --porcelain; git diff --name-only cc5d5ba47..HEAD`. expected: empty porcelain; allowed path list.

**Acceptance:**
- Commit exists with `docs(adr): record file-path race residual` and `Bd: rc-ih9so`.
- Worktree is clean; only allowed paths are in the commit range.
- `.bless.json` and `.review.json` are committed inside the change directory.

- [x] 1.4
