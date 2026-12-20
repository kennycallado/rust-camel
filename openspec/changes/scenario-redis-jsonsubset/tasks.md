# Tasks: scenario-redis-jsonsubset

Single-phase change (mission order: full flow, single phase). Crate under
change: `camel-integration-test` only (probe-proven owner of the redis
validate grammar; camel-cli is the shell). Blessed spec:
`openspec/changes/scenario-redis-jsonsubset/` (spec bless APPROVE, hash
`sha256:ea0cd403647d64ccdcee7c3c59702ba98c189da18aa75ba555deec177ed2a88e`).

## camel-integration-test

### Task 1.1: Reject `jsonSubset` redis cells at document load

**Files:**
- `crates/camel-integration-test/src/document/redis_target.rs` (modified)

**Steps:**
1. In `crates/camel-integration-test/src/document/redis_target.rs`, add a
   private helper next to `redis_expectation_from_value`:
   `fn reject_json_subset_cells(value: &Value, index: usize) -> Result<(), DocError>`
   where `Value` is the crate's existing `camel_api::Value` import alias
   (= `serde_json::Value`). It walks the raw expectation node: if `value` is
   an object with a `"rows"` entry that is an array, iterate rows; for each
   row that is an array, iterate cells; if a cell is an object with exactly
   one key `"jsonSubset"` (sole-key rule, any payload including null), return
   `Err(DocError::Validation { index, message })` with message exactly:
   `redis expectation: row {row_index} cell {cell_index}: ` + backticked
   `jsonSubset` + ` never matches a redis cell — cells hold strings, numbers, or null, never JSON objects; match the JSON text with ` + backticked
   `equals` + `, ` + backticked `contains` + `, or ` + backticked `regex`
   (wording per design.md §The rejection). Non-array rows/cells are skipped
   (the shared parser owns their errors). Return `Ok(())` otherwise.
2. Call `reject_json_subset_cells(value, index)?` as the FIRST statement of
   `redis_expectation_from_value`, before the existing
   `super::validate::sql_expectation_from_value(value, index)?` call, so the
   redis-specific diagnostic owns every `jsonSubset` payload form (including
   `{jsonSubset: null}`, which the shared parser would otherwise reject as
   "`jsonSubset` must be an object" without coordinates).
3. Do not touch `columns`/`unordered`/`ttl` handling, the bound-only path, or
   any other file. No matcher change in camel-matchers; no camel-cli change.

**Tests:** (colocated `#[cfg(test)] mod tests` in the same file already has
the `parse_case` helper that writes a tempdir `.test.yaml` and calls
`parse_scenario_document`; follow the existing test style
`assert_validation_naming`/`assert_validation_index` where it fits)

1. name: `redis_json_subset_cell_is_load_error`
   - setup: none (parse-level).
   - action: `parse_case` a document with `routeFiles: [routes.yaml]` and one
     action `- validate:` with `target: {redis: {datasource: statedb, key: k,
     type: hash}}` and `expectation: {rows: [[{jsonSubset: {k: "1"}}, "v"]]}`.
   - assert: parse fails; match ONCE on the error as
     `DocError::Validation { index, message }` (do not reuse
     `assert_validation_naming` per needle — it consumes the error), then
     `assert!(index == 0)` and one `assert!(message.contains(needle))` per
     needle: `jsonSubset`, `row 0`, `cell 0`, `equals`, `contains`, `regex`.
   - command: `cargo test -p camel-integration-test redis_json_subset_cell_is_load_error`
   - expected: FAILS before the implementation (the document loads today);
     PASSES after.
2. name: `redis_json_subset_null_payload_names_coordinates`
   - setup: none.
   - action: `parse_case` a redis hash validate whose expectation carries a
     VALID first row (`["f1", "v1"]`) and an offending second row
     `["f2", {jsonSubset: null}]` (offending cell at row 1, cell 1).
   - assert: parse fails; match ONCE on
     `DocError::Validation { index, message }`, then `assert!(index == 0)` and
     per-needle `contains` asserts: `row 1`, `cell 1`, `equals`, `contains`,
     `regex` — proving the pre-parse check owns the null-payload form with
     coordinates.
   - command: `cargo test -p camel-integration-test redis_json_subset_null_payload_names_coordinates`
   - expected: FAILS before the implementation (today's message is the generic
     "`jsonSubset` must be an object" without row/cell); PASSES after.
3. name: `redis_json_subset_bound_only_loads`
   - setup: none.
   - action: `parse_case` a redis hash validate with
     `expectation: {count: 1}` (bound shape, no rows).
   - assert: parse succeeds.
   - command: `cargo test -p camel-integration-test redis_json_subset_bound_only_loads`
   - expected: PASSES before and after (regression guard for the bound path).
4. name: `redis_json_subset_scalar_cell_matchers_still_load`
   - setup: none.
   - action: `parse_case` a redis hash validate with
     `expectation: {rows: [["f", {equals: "{\"k\": \"1\"}"}]]}`.
   - assert: parse succeeds (the remedy path is grammatical).
   - command: `cargo test -p camel-integration-test redis_json_subset_scalar_cell_matchers_still_load`
   - expected: PASSES before and after (regression guard for scalar cells).
5. name: `redis_json_subset_names_row_and_cell`
   - setup: none.
   - action: `parse_case` a redis `type: list` validate (two-cell schema:
     index, value) with `rows: [[0, "a"], [{jsonSubset: {k: "1"}}, "b"]]`
     (offending cell at row 1, cell 0).
   - assert: parse fails with `DocError::Validation`, `index == 0`; message
     contains `row 1` and `cell 0`.
   - command: `cargo test -p camel-integration-test redis_json_subset_names_row_and_cell`
   - expected: FAILS before the implementation; PASSES after.
6. name: `redis_multi_key_json_subset_cell_is_literal` (added per holistic
   review round 1, legitimate-minor: pin the sole-key carve-out the delta
   makes normative — "a rows cell whose SINGLE matcher key is `jsonSubset`")
   - setup: none.
   - action: `parse_case` a redis hash validate with
     `expectation: {rows: [[{equals: "x", jsonSubset: {k: "1"}}, "v"]]}` —
     a MULTI-key cell that happens to contain a `jsonSubset` key.
   - assert: parse SUCCEEDS — the cell is a literal `equals` object under the
     shared dual grammar (validate.rs `map.len() == 1` gate), so the redis
     rejection must NOT fire; the redis message must not appear.
   - command: `cargo test -p camel-integration-test redis_multi_key_json_subset_cell_is_literal`
   - expected: PASSES before and after the implementation (boundary pin —
     guards future drift in either `len() == 1` site).

TDD order: write the five tests first, run them, verify tests 1/2/5 fail and
3/4 pass, then implement steps 1–2 until all five pass.

**Acceptance:**
- `cargo test -p camel-integration-test json_subset` runs all six jsonSubset
  tests green (tests 1/2/5 were red before the implementation, 3/4/6 are
  boundary/regression guards that stay green throughout).
- `cargo test -p camel-integration-test redis_json_subset` runs the five
  primary tests green (test 6 matches the broader `json_subset` filter).
- `cargo test -p camel-integration-test` exits 0 (existing parse tests in
  `doc_parse_test.rs` and `redis_target.rs` unchanged and green).
- `cargo clippy -p camel-integration-test --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-integration-test` exits 0 (workspace
  `cargo fmt --check --all` re-verified at STAGE 4).
- No new `unwrap()` outside tests (`cargo xtask lint-unwrap` clean).
- Existing partner-body control `expect_reply_json_subset_on_direct_body`
  (tests/direct_reply_test.rs) untouched and still green.

- [x] 1.1

### Task 1.2: Update scenario-redis docs to the load-time rejection

**Files:**
- `docs/src/testing/scenario-redis.md` (modified)

**Steps:**
1. In `docs/src/testing/scenario-redis.md`, replace ONLY line 92 (the
   silent-behavior sentence, currently exactly:
   `Redis cells are strings or numbers, never JSON objects. A `jsonSubset` cell therefore loads without error but never matches.`)
   with exactly:
   `Redis cells are strings or numbers, never JSON objects. A `jsonSubset` cell is a load error: doc-validation naming the action index, the row, and the cell.`
   Line 93 (`Use `equals`, `regex`, `contains`, `startsWith`, or `endsWith` on redis cells.`)
   stays UNTOUCHED — all five scalar verbs remain documented as working on
   redis cells (design.md §Other matchers on redis cells). Change no other
   line of the page.
2. Change no other doc file. `scenario-sql.md` / `scenario-surreal.md` stay
   untouched (their cells can hold objects; out of scope per design.md).

**Tests:**
1. name: docs-disposition-check (non-Rust, editorial)
   - setup: the blessed design.md §Docs disposition names this one file.
   - action: `grep -n -A1 'jsonSubset' docs/src/testing/scenario-redis.md` —
     shows line 92 (new rejection wording) AND line 93 (the five-verb remedy
     list) together, proving both the replacement and the untouched remedy
     line.
   - assert: line 92 states the load-time rejection (action index, row, cell);
     line 93 still lists `equals`, `regex`, `contains`, `startsWith`,
     `endsWith`.
   - command: `grep -n -A1 'jsonSubset' docs/src/testing/scenario-redis.md`
   - expected: two lines starting at line 92 with the content above.
2. name: old-wording-removed (non-Rust, editorial)
   - setup: none.
   - action: `grep -n "loads without error but never matches" docs/src/testing/scenario-redis.md`
   - assert: NO match — the command must exit with grep's no-match status (1)
     and print nothing (a `grep -c` printing `0` with exit 0 is NOT the
     expected shape).
   - command: `grep -n "loads without error but never matches" docs/src/testing/scenario-redis.md; echo "exit=$?"`
   - expected: `exit=1`, no output lines.

**Acceptance:**
- `grep -n "loads without error but never matches" docs/src/testing/scenario-redis.md; echo $?`
  exits 1 (no match).
- `grep -n -A1 'jsonSubset' docs/src/testing/scenario-redis.md` shows the new
  rejection wording on line 92 and the unchanged five-verb remedy list on
  line 93.
- `git -C /home/shared/rust-camel-worktrees/scenario-redis-jsonsubset diff --stat docs/` names exactly one changed file.
- `cd docs && mdbook test` passes for the changed page, run DIRECTLY in this
  task — `scripts/gates-local.sh` skips `doc-guide-test` by default
  (docs-toolchain gate left to CI), so this task's own run is the local
  evidence.

- [x] 1.2
