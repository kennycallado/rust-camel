# Tasks: lint-secrets-hatch

## Phase 1: hatch comments (single-phase change)

One task; matches `design.md ## Phases` ("Single-phase: one implementation
task, then the gate sweep").

### Task 1.1: Suppress the two fixture lint-secrets violations in run_tests.rs

**Files**
- `crates/camel-cli/src/commands/run_tests.rs` (modified — comment lines only)

**Steps**
1. In `credential_fixture_details()` (fn at run_tests.rs:1112, doc comment
   1110, inside the `#[cfg(test)]`-module fixture builder), insert this
   standalone comment line directly
   above the `let slot = format!` invocation that builds the padded sentinel
   token (currently line 1117):

   ```rust
   // allow-secret: test fixture sentinel token, no credential
   ```

2. In the same block expression, insert this standalone comment line directly
   above the second `format!` invocation, the one that builds the fixture
   rejection text embedding `{slot}` in the fake URI
   `https://user:{slot}@host/x` (currently line 1118):

   ```rust
   // allow-secret: test fixture URI text, no credential
   ```

3. Change nothing else in the file or the repo: no string content, no logic,
   no test assertions, no reformatting of surrounding lines. The diff on
   `crates/` must be exactly two inserted comment lines.
4. Run `cargo fmt --check --all`: standalone statement-leading comments are
   fmt-stable; if fmt would reflow them, STOP and report
   `fmt-conflict: <detail>` instead of moving the comments.
5. Run `cargo xtask lint-secrets`: exit 0 expected. Both hatches sit inside
   their suppression windows (window = two lines above the macro invocation
   start down to the flagged keyword's own line; `scripts/xtask/src/main.rs`
   push_violation closure).
6. Run the owning suite (command below) to prove the comments changed nothing
   behaviourally.

**Tests**
- name: `lint-secrets-green` (lint gate, not a `#[test]` fn)
  - setup: worktree `feature/lint-secrets-hatch` with the two comment lines
    inserted above lines 1117/1118 of
    `crates/camel-cli/src/commands/run_tests.rs`
  - action: run the lint
  - assert: exit code 0 and no `SECRET LEAKAGE VIOLATIONS` block in stdout
  - command: `cargo xtask lint-secrets`
  - expected before implementation: FAILS with 2 violations
    (`run_tests.rs:1117` and `:1118`, rule "sensitive field name in format
    macro", plus trailing `lint-secrets: FAILED`) — red state verified
    empirically by the conductor on this worktree before dispatch
- name: `run_tests lib suite unchanged` (existing suite; NO new test is
  authored — the order forbids assertion changes)
  - setup: same worktree, after steps 1-2
  - action: run the owning suite for the binary that holds `run_tests.rs`
  - assert: exit code 0, `0 failed` in the summary (suite result identical to
    main, where the suite passes)
  - command: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --lib`
  - expected before implementation: passes on `main` (comment insertions are
    compiled away; red/green proof is carried by the lint gate above)

**Acceptance**
- `cargo xtask lint-secrets` exits 0 with zero violations (proposal.md
  acceptance criteria 1-2: both flagged lines suppressed with reasons naming
  what the strings are; nothing parked, since both are fixtures)
- `git diff main...HEAD -- crates/` is exactly two added lines, each matching
  `^\+.*// allow-secret:` (proposal.md acceptance criterion 4: comment-only
  diff)
- `git diff main...HEAD --stat` names ONLY paths under
  `crates/camel-cli/src/commands/run_tests.rs` and
  `openspec/changes/lint-secrets-hatch/` (closes proposal.md AC4's second
  half: no stray change outside the two allowed paths)
- `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --lib` exits 0 (proposal.md acceptance criterion 3)
- `cargo fmt --check --all` exits 0 (mission gate)
- `cargo xtask lint-log-redaction` exits 0 (mission gate)
- `openspec validate lint-secrets-hatch --type change` exits 0 (mission gate)

- [x] 1.1
