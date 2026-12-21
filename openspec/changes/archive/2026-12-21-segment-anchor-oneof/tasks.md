# Tasks: segment-anchor-oneof

Single-phase change (design.md ## Phases: no phase decomposition). One
task in one crate.

## camel-lint

### Task 1.1: Segment-anchor the permission oneOf marker match

**Precondition (plan-review finding 1; plan-bless round 1 fix):** the
worktree must be CLEAN when implementation starts — `git status --short`
shows NO staged, unstaged, or untracked changes (the conductor commits
tasks.md and `.bless.json` with the plan commit before STAGE 3, so the
tree is empty at that point; the change artifacts live in HEAD, not as
untracked files). History: a stray orphan `#[cfg(test)]` line at
rschema.rs:69 (leftover from the design-probe harness, found by plan
review) was reverted with
`git checkout -- crates/camel-lint/src/rules/rschema.rs` before the plan
commit. If `crates/**` shows ANY modification when you start, STOP and
report instead of editing.

**Files:**
- `crates/camel-lint/src/rules/rschema/permission.rs` (modified)

**Steps:**
1. TDD phase A (red proof first — tests written BEFORE the predicate
   rewrite, run against the untouched substring guard): append a
   `#[cfg(test)] mod tests` module to permission.rs with the helper fns
   and tests 1-4 specified below. Seam (from blessed design.md ## Test
   seam decision): hand-written schemas via
   `jsonschema::validator_for` + `validator.iter_errors(&instance)` on
   instance `{"resource": {}}`, error tree walked with the real
   `collect_permission_oneof_paths`. Helper fns:
   `fn oneof_schema(def_name: &str) -> serde_json::Value` — `$defs` def
   named `def_name` holding `{"oneOf": [three object branches: each
   `{"type": "object", "properties": {"literal"|"header"|"property":
   {"type": "string"}}, "required": [that-key], "additionalProperties":
   false}]`}; root object with
   `"properties": {"resource": {"$ref": "#/$defs/{def_name}"}}` and
   `"additionalProperties": false`.
2. Run `cargo test -p camel-lint --lib permission_oneof` and OBSERVE the
   red: test `permission_oneof_suffix_named_def_does_not_match` FAILS
   (the substring marker false-matches
   `/$defs/LegacyRouteDslPermissionValueSource/oneOf` — probe-confirmed),
   tests `permission_oneof_real_def_matches`,
   `permission_oneof_extended_named_def_does_not_match`, and
   `permission_oneof_branch_required_noise_skipped` PASS. Record this
   output in the task report as the TDD red evidence. Do not proceed
   with a different red shape.
3. In permission.rs, delete the `PERMISSION_VALUE_SOURCE_ONEOF_MARKER`
   substring constant and add a private helper:
   `fn is_permission_value_source_oneof(schema_path: &str) -> bool` —
   walks `schema_path.split('/')` RAW (no `.filter(|s| !s.is_empty())`,
   empty pointer tokens preserved), tracking `prev`; returns `true`
   exactly when `prev == "RouteDslPermissionValueSource" && segment ==
   "oneOf"` for some adjacent pair. Mirrors the existing
   `permission_value_source_field` prev-walk loop style. No allocation.
4. In `collect_permission_oneof_paths`, replace the
   `OneOfNotValid` guard `.schema_path().as_str().contains(PERMISSION_VALUE_SOURCE_ONEOF_MARKER)`
   with `.schema_path().as_str()` fed to
   `is_permission_value_source_oneof`. The arm body
   (`out.push(err.instance_path().as_str().to_owned())`), the recursion
   arm, and the double guards in `rschema.rs` stay byte-identical.
   (Tree compiles after this step: the helper exists, the constant and
   its only usage are gone.)
5. Update ALL THREE doc comments in permission.rs that carry the marker
   semantics: (a) the module doc comment — state the injected oneOf
   shape (`/$defs/RouteDslPermissionValueSource/oneOf`), why
   segment-anchor not substring (probe-confirmed false-match class: a
   SUFFIX-named def e.g. `LegacyRouteDslPermissionValueSource` embeds
   the marker contiguously; `RouteDslPermissionValueSourceExtended`
   does NOT — bd rc-bu7gt's claimed shape was wrong), and correct the
   stale "jsonschema 0.52.1" version reference to the workspace's 0.60.2
   (`schema_path()` returns `&Location`; only `as_str()` is usable
   because `Location::segments()`/`iter()` discard empty tokens);
   (b) the `collect_permission_oneof_paths` doc comment — reword the
   match rule from "schema path contains [PERMISSION_VALUE_SOURCE_ONEOF_MARKER]"
   to the adjacent-raw-segment-pair contract, dropping the now-dead
   intra-doc link; (c) the new helper's doc comment — why empty pointer
   tokens are preserved (a
   `/$defs/RouteDslPermissionValueSource//oneOf` path must NOT match —
   raw adjacency keeps the old substring's exactness).
6. Add test 5 (`permission_oneof_empty_pointer_token_does_not_match`)
   to the tests module (its subject `is_permission_value_source_oneof`
   now exists). Its pre-rewrite red (compile failure of the whole
   `mod tests`) is only theoretically observable and is NOT re-run —
   the empty-token exactness is pinned by the assertion itself, which
   the plan reviewer hand-verified against the raw-split semantics.
7. Run `cargo test -p camel-lint --lib permission_oneof` — all five
   tests GREEN.
8. Run `cargo test -p camel-lint` (full lane regression: the 15
   existing pipeline permission tests in
   `crates/camel-lint/src/rules/rschema/tests.rs` pass UNCHANGED —
   `git diff --stat` must show tests.rs untouched).
9. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-lint --all-targets -- -D warnings` on the
   worktree; fix any issue.

**Tests:** (executable spec — name, arrange, act, assert)
- `permission_oneof_real_def_matches`: setup = `oneof_schema("RouteDslPermissionValueSource")`
  validated against `{"resource": {}}`; act = walk top-level errors
  with `collect_permission_oneof_paths`; assert = out == [`"/resource"`]
  (the oneOf failure's instance path). Command:
  `cargo test -p camel-lint --lib permission_oneof_real_def_matches`.
  Expected: green in TDD phase A AND after the rewrite (behavior
  preserved).
- `permission_oneof_suffix_named_def_does_not_match`: setup = `oneof_schema("LegacyRouteDslPermissionValueSource")`
  validated against `{"resource": {}}` (schema path
  `/$defs/LegacyRouteDslPermissionValueSource/oneOf`); act = walk with
  the real collector; assert = out is EMPTY (the old substring matched
  this path — probe-confirmed false match). Command:
  `cargo test -p camel-lint --lib permission_oneof_suffix_named_def_does_not_match`.
  Expected: RED in TDD phase A (observable red, step 2), GREEN after
  the rewrite. This is the TDD proof of the fix.
- `permission_oneof_extended_named_def_does_not_match`: setup = `oneof_schema("RouteDslPermissionValueSourceExtended")`
  validated against `{"resource": {}}`; act = walk with the real
  collector; assert = out is EMPTY. Command:
  `cargo test -p camel-lint --lib permission_oneof_extended_named_def_does_not_match`.
  Expected: green in phase A AND after (pins the corrected bd claim).
- `permission_oneof_branch_required_noise_skipped`: setup = run the
  `oneof_schema("RouteDslPermissionValueSource")` validation; SETUP
  ASSERT (non-vacuous guard, plan-review finding 4 + plan-bless round 1
  fix): unwrap the single top-level `OneOfNotValid` error's `context`,
  assert it contains EXACTLY 3 branch error groups (one per oneOf
  branch) AND every group is NON-EMPTY with at least one `Required`
  error (with instance `{"resource": {}}` every branch fails its
  `required` key — fail the test loudly if schema/version drift yields
  a different shape, so neither a wrong group count NOR a zero-error
  group can pass vacuously); act = feed each nested branch error
  individually to `collect_permission_oneof_paths`; assert = out is
  EMPTY for every branch error (per-branch `required` noise under the
  branch path `/$defs/<DefName>/oneOf/<N>/required` never matches; only the
  `OneOfNotValid` node matches). Command:
  `cargo test -p camel-lint --lib permission_oneof_branch_required_noise_skipped`.
  Expected: green in phase A AND after.
- `permission_oneof_empty_pointer_token_does_not_match`: setup = the
  predicate seam directly (a schema cannot emit empty def-name tokens):
  act = `is_permission_value_source_oneof("/$defs/RouteDslPermissionValueSource//oneOf")`
  and also
  `is_permission_value_source_oneof("/$defs/RouteDslPermissionValueSource/oneOf")`;
  assert = first returns `false` (empty pointer token breaks adjacency
  — exactness equal to the old substring), second returns `true`.
  Command:
  `cargo test -p camel-lint --lib permission_oneof_empty_pointer_token_does_not_match`.
  Expected: its red is only theoretical post-reorder (see step 6); green
  after the rewrite.

**Acceptance:**
- `cargo test -p camel-lint --lib permission_oneof` exits 0 with all
  five new tests passing.
- `cargo test -p camel-lint` exits 0 — the 15 existing permission
  value-source pipeline tests pass UNCHANGED, and the FULL changed-path
  set (staged + unstaged + untracked, checked via
  `git status --porcelain` AND `git diff --name-only HEAD`, which
  `git diff` alone does not cover) contains exactly
  `crates/camel-lint/src/rules/rschema/permission.rs` among `crates/**`
  paths (one-file scope): NO change to
  `crates/camel-lint/src/rules/rschema/tests.rs` or
  `crates/camel-lint/src/rules/rschema.rs`.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-lint --all-targets -- -D warnings` exits 0.
- `PERMISSION_VALUE_SOURCE_ONEOF_MARKER` no longer appears anywhere in
  the crate (`grep -rc PERMISSION_VALUE_SOURCE_ONEOF_MARKER crates/camel-lint/src`
  = 0 matches); `git diff HEAD -- crates/camel-lint/src/rules/rschema.rs`
  is empty (covers staged changes too — double guards + diagnostic text
  byte-identical).
- TDD red evidence from step 2 recorded in the task report (test 2
  failed against the untouched guard with the substring false-match).

- [x] 1.1
