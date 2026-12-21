# Tasks: permission-value-source-spec

Single-phase change (no `## Phase N` headings; design.md has no Phases
section). Spec-only: no production code, no Rust additions — existing
implementation and tests are cited as evidence. Blessed artifacts
(proposal.md, design.md, specs/dsl/spec.md at commit `b779312f1`) are
IMMUTABLE for every task below: a mismatch is STOP-and-report, never an
edit.

## OpenSpec delta validation

### Task 1.1: Delta structure and canon wording verification

**Files:**
- `openspec/changes/permission-value-source-spec/specs/dsl/spec.md` (read-only this task)
- `openspec/changes/permission-value-source-spec/design.md` (read-only this task)

**Steps:**
1. Blessed-artifact integrity gate (run FIRST, before any other check):
   `git -C /home/shared/rust-camel-worktrees/permission-value-source-spec diff b779312f1 -- openspec/changes/permission-value-source-spec/proposal.md openspec/changes/permission-value-source-spec/design.md openspec/changes/permission-value-source-spec/specs/dsl/spec.md`
   must produce EMPTY output. If it shows any diff: STOP and report
   `blessed-drift: <file(s) + diffstat>` — do NOT edit the drifted file.
2. Count all requirement headings in the delta:
   `grep -c '^### Requirement:' openspec/changes/permission-value-source-spec/specs/dsl/spec.md` must print `1`.
3. Separately match the expected blessed title:
   `grep -c '^### Requirement: Permission value sources enforce exactly-one at parse time$' openspec/changes/permission-value-source-spec/specs/dsl/spec.md` must print `1`.
4. Count the scenarios: `grep -c '^#### Scenario:' openspec/changes/permission-value-source-spec/specs/dsl/spec.md` must print `7`.
5. Compare the full diagnostic phrase after normalizing line wraps (grep
   is line-based and the delta wraps the phrase across lines):
   `tr '\n' ' ' < openspec/changes/permission-value-source-spec/specs/dsl/spec.md | grep -c 'must specify exactly one of: literal, header, or property'` must print `1` (wrap-normalized match), and
   `grep -c 'must specify exactly one of: literal, header, or property' crates/camel-dsl/src/yaml.rs` must be ≥ 1 (runtime source, hit on line ~605).
6. Verify the AC2 record is present in design.md:
   `grep -c 'crates/camel-dsl/README.md' openspec/changes/permission-value-source-spec/design.md` must be ≥ 1, and the design.md AC2 section must contain the word `stale` describing the README precedence sentence.
7. Run `cd /home/shared/rust-camel-worktrees/permission-value-source-spec && openspec validate permission-value-source-spec --type change --json` — require `valid: true`, `issues: []`, exit 0.
8. Run `cd /home/shared/rust-camel-worktrees/permission-value-source-spec && openspec validate permission-value-source-spec --type change --strict --json` — require `valid: true`, `issues: []`, exit 0.

**Tests:** (executable checks — commands above ARE the tests)
- `blessed-artifacts-clean`: worktree at plan-bless state → run step 1 → empty diff output.
- `delta-requirement-count`: same state → run step 2 → exact output `1`.
- `delta-requirement-title`: same state → run step 3 → exact output `1`.
- `delta-scenario-count`: same state → run step 4 → exact output `7`.
- `canon-wording-parity`: same state → run step 5 → wrap-normalized delta match `1`; yaml.rs ≥ 1.
- `ac2-record-present`: same state → run step 6 → count ≥ 1 and `stale` present in the AC2 section.
- `validate-strict-zero-issues`: same state → run steps 7–8 → both exit 0 with `issues: []`.

**Acceptance:**
- All seven executable checks pass with the exact expected outputs.
- The three blessed artifacts are byte-identical to commit `b779312f1` (step 1 empty diff).
- No file modified by this task (`git -C /home/shared/rust-camel-worktrees/permission-value-source-spec status --short` unchanged afterwards).

- [x] 1.1

### Task 1.2: Scenario-to-test grounding audit

**Files:**
- `openspec/changes/permission-value-source-spec/specs/dsl/spec.md` (read-only reference)
- `openspec/changes/permission-value-source-spec/design.md` (read-only reference)
- `crates/camel-dsl/src/yaml.rs` (read-only reference)
- `crates/camel-dsl/src/route_ast.rs` (read-only reference)

**Grounding fixture set (EXACT — seven tests):**
`parse_security_policy_permission_full_shape` (grounds single-literal and
single-header scenarios), `parse_security_policy_permission_property_single_key_resolves`
(single-property), `parse_security_policy_permission_no_source_key_rejected`
(no-source-key), `parse_security_policy_permission_multi_key_resource_rejected`
and `parse_security_policy_permission_multi_key_action_rejected`
(two-sources), `parse_security_policy_permission_all_three_source_keys_rejected`
(three-sources), `parse_security_policy_permission` (absent-field default).
design.md §Probe additionally names TWO adjacent-rejection tests in their
own context bullet (`parse_security_policy_permission_empty_policy_rejected`,
`parse_security_policy_permission_with_all_required_rejected`) — these are
context, NOT part of the grounding set; the audit must not count them as
scenario fixtures.

**Steps:**
1. For each of the seven grounding tests, confirm the fixture exists:
   `grep -c "fn <test-fn-name>()" crates/camel-dsl/src/yaml.rs` must print `1` (the `()` anchor prevents the bare name matching its nine `_suffix` siblings).
2. Extract each grounding test body for assertion checks:
   `awk '/^    fn <test-fn-name>\(\)/{f=1} f&&/^    \}$/{print; f=0} f' crates/camel-dsl/src/yaml.rs` — the extraction spans from the exact `fn <name>()` signature line to its four-space-indented closing brace. Require the extracted body to be NONEMPTY before running any zero-match check; an empty extraction is an audit failure (`extraction-empty: <name>`), not a pass.
3. Assertion inventory per rejection row, checking individual claims (not whole rows):
   - `parse_security_policy_permission_multi_key_resource_rejected` body: `exactly one` count ≥ 1; source names `literal` and `header` each ≥ 1; `(set:` count = 0.
   - `parse_security_policy_permission_multi_key_action_rejected` body: `exactly one` count ≥ 1; source names `header` and `property` each ≥ 1; `(set:` count = 0.
   - `parse_security_policy_permission_all_three_source_keys_rejected` body: `exactly one` count = 0; source names `literal`, `header`, `property` each ≥ 1; `(set:` count = 0.
   - `parse_security_policy_permission_no_source_key_rejected` body: `none set` count ≥ 1; `exactly one` count ≥ 1.
   Interpretation to record in the task result: the source-name assertions
   match the fixed diagnostic prefix and the found-set rendering, but they
   do NOT prove set composition or ordering; the full diagnostic phrase,
   the `(set: …)` format, and the canonical ordering are code-backed only
   (`yaml.rs:589-606`). The two-key tests additionally assert `exactly
   one`; the three-key test does not.
4. Null-semantics audit, SEPARATE from the seven scenarios (no dedicated
   fixtures exist; all three claims are code-backed, verified by reading):
   - Explicit-null siblings count as absent: `RouteDslPermissionValueSource`
     fields are `Option<String>` with `#[serde(default)]`
     (`crates/camel-dsl/src/route_ast.rs:343-350`); the found-list maps
     `.as_ref()` (yaml.rs:589-593), so a null sibling next to one non-null
     source is accepted.
   - All-null or empty mapping fails with `(set: none set)`: found-list
     empty branch, yaml.rs:598-600.
   - Per-field defaults are independent: omitted or explicitly-null
     `resource`/`action` each fall back to `x-resource`/`x-action` via
     per-field `unwrap_or` (yaml.rs:884-897).
   Record each claim with its code anchor in the task result. Add NO
   tests; write no code.
5. Confirm design.md §Probe names exactly the seven grounding tests in
   its grounding bullets plus the two adjacent-rejection tests in the
   adjacent bullet (grep each of the nine names in design.md; the seven
   grounding names must each appear in a grounding bullet, the two
   adjacent names only in the adjacent-rejections bullet).
6. Report in the task result: the seven-row scenario→test mapping table
   with PER-CLAIM strength labels (each claim marked test-asserted or
   code-backed per steps 3-4), plus the three null-semantics claims with
   their code anchors.

**Tests:** (executable checks — the greps/awk above ARE the tests)
- `fixture-exists-<test-fn-name>`: for each of the seven names → `grep -c "fn <test-fn-name>()" crates/camel-dsl/src/yaml.rs` → exact output `1`.
- `body-extraction-nonempty-<test-fn-name>`: step-2 awk → nonempty output for each of the seven.
- `two-key-asserts`: step-3 counts for the two two-key bodies as specified.
- `three-key-asserts`: step-3 counts for the three-key body as specified.
- `zero-key-asserts`: step-3 counts for the zero-key body as specified.
- `no-set-list-assert`: `(set:` count = 0 in each of the three multi-key bodies.
- `design-evidence-names-match`: each of the nine names greps ≥ 1 hit in design.md.

**Acceptance:**
- All executable checks pass with the expected counts.
- The mapping table covers every delta scenario exactly once, with
  per-claim strength labels (not row-level labels).
- The three null-semantics claims are recorded with code anchors, labeled
  code-backed, and no test or code file was touched.

- [x] 1.2

## Evidence runs

### Task 2.1: Targeted camel-dsl permission tests as evidence

**Files:**
- none (evidence run; no file modified)

**Steps:**
1. Verify disk headroom: `df --output=avail -BG /home/shared | tail -1` must report ≥ 15G before running.
2. Run the targeted evidence suite from the dispatched worktree (use the
   absolute path as cwd, do not assume an exported `$WT`):
   `cd /home/shared/rust-camel-worktrees/permission-value-source-spec && CARGO_TARGET_DIR=/home/shared/tmp/permission-value-source-spec/target TMPDIR=/home/shared/tmp cargo test -p camel-dsl --lib security_policy_permission`
3. On ANY nonzero exit — including build/compile failures — STOP and
   report `evidence-failure: <exit code + relevant output>`. Do NOT
   modify code, tests, or fixtures (the suite is evidence, not a fix
   target).
4. Record in the task result: exit code, the exact `test result:` line
   (expected `13 passed; 0 failed; 0 ignored`), and the passing list
   containing all ten cited `yaml::tests::parse_security_policy_permission*`
   tests plus the three `compile::tests::compile_security_policy_permission*`
   tests.

**Tests:** (executable check — the run above IS the test)
- `targeted-permission-suite-green`: warm target dir → run step 2 → exit 0, `13 passed; 0 failed; 0 ignored`, all ten cited test names present in the passing list.

**Acceptance:**
- Exit code 0 and the exact `test result:` counts recorded in the task result.
- All ten cited test names (`parse_security_policy_permission`, `_full_shape`, `_with_all_ttl`, `_empty_policy_rejected`, `_with_all_required_rejected`, `_multi_key_resource_rejected`, `_multi_key_action_rejected`, `_all_three_source_keys_rejected`, `_no_source_key_rejected`, `_property_single_key_resolves`) appear passing.
- No files modified by this task (`git -C /home/shared/rust-camel-worktrees/permission-value-source-spec status --short` shows no new entries afterwards).

- [x] 2.1

### Task 2.2: Canon spec integrity validation

**Files:**
- none (validation run; no file modified)

**Steps:**
1. Run `cd /home/shared/rust-camel-worktrees/permission-value-source-spec && openspec validate --specs --json`.
2. Parse the summary and require the EXACT dispatched baseline:
   `totals.items == 182`, `totals.passed == 182`, `totals.failed == 0`.
   Equal-but-different counts (e.g. items==passed==181) are a FAILURE —
   the canon set must match the dispatch baseline exactly.
3. Record the totals in the task result. If any canon spec fails or the
   totals deviate from the baseline: STOP and report
   `canon-broken: <spec id / totals + issue>` — do not fix canon in this
   change (out of writable zone).

**Tests:** (executable check — the run above IS the test)
- `canon-specs-all-valid`: worktree at plan-bless state → run step 1 → exit 0 and summary exactly `items: 182, passed: 182, failed: 0`.

**Acceptance:**
- Exit 0 and recorded totals exactly `items=182, passed=182, failed=0`.
- No files modified by this task.

- [x] 2.2
