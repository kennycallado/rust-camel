# Tasks: json-schema-budget-atomic

## camel-json-schema

### Task 1.1: Make `Budget::record` atomic on rejection, add unit tests, and document the invariant

Covers `openspec/changes/json-schema-budget-atomic/specs/json-schema-validation/spec.md` (`### Requirement: Schema reference resolution is confined`): the 3 new atomic-budget scenarios (`resource-count rejection leaves budget state unchanged`, `total-byte rejection leaves budget state unchanged and preserves remaining resource slots`, `resource-count rejection takes precedence when both caps would be exceeded`) plus regression verification of all 15 preserved confinement scenarios via the existing `camel-json-schema` integration suite.

**Files:**
- `crates/camel-json-schema/src/retriever.rs` (modified)
- `crates/camel-json-schema/CONTEXT.md` (modified)

**Steps:**
1. In `crates/camel-json-schema/src/retriever.rs`, add a `#[cfg(test)] mod tests` block at the bottom of the file containing the 4 unit tests specified in the Tests section below. Use `.expect("budget admission succeeds")` (descriptive `.expect` messages) rather than `.unwrap()` for test setup calls, and use `matches!` rather than `assert_eq!` on `SchemaError` (because public `SchemaError` in `crates/camel-json-schema/src/error.rs` intentionally does not derive `PartialEq`).
2. Run `cargo test -p camel-json-schema --lib retriever::tests` inside the worktree via `nix develop -c` and confirm all 4 new unit tests fail against the existing `Budget::record` implementation.
3. Refactor `Budget::record(&mut self, canonical_path: &Path, bytes: u64) -> Result<(), SchemaError>` in `crates/camel-json-schema/src/retriever.rs` into a validate-then-commit sequence:
   - First check `if self.seen.contains(canonical_path) { return Ok(()); }` (read-only lookup via `Borrow<Path>`, avoiding allocation on already-admitted and rejected paths).
   - Compute `let resources = self.resources.checked_add(1).ok_or(SchemaError::TooManyResources { limit: MAX_RESOURCES })?;` and return `Err(SchemaError::TooManyResources { limit: MAX_RESOURCES })` if `resources > MAX_RESOURCES`, without mutating any field.
   - Compute `let total_bytes = self.total_bytes.checked_add(bytes).ok_or(SchemaError::TotalBudgetExceeded { limit: MAX_TOTAL_BYTES })?;` and return `Err(SchemaError::TotalBudgetExceeded { limit: MAX_TOTAL_BYTES })` if `total_bytes > MAX_TOTAL_BYTES`, without mutating any field.
   - Only after all checks succeed, commit all three fields together: `self.seen.insert(canonical_path.to_path_buf());`, `self.resources = resources;`, `self.total_bytes = total_bytes;`, and return `Ok(())`.
4. Update the rustdoc comment on `Budget::record` in `crates/camel-json-schema/src/retriever.rs` to state that rejected admissions leave the budget state unchanged.
5. In `crates/camel-json-schema/CONTEXT.md`, under `## Resource budgets` (at the end of the paragraph ending with `Every cap fails closed: SchemaError::TooManyResources and SchemaError::TotalBudgetExceeded name the limit they enforced.`), add one sentence stating that rejected admissions leave the resource budget unchanged (no path is recorded in `seen`, and neither the resource count nor total bytes advances).
6. Run `cargo test -p camel-json-schema`, `cargo fmt --check --all`, `cargo clippy -p camel-json-schema --all-targets -- -D warnings`, `cargo xtask lint-unwrap`, `cargo xtask lint-context-citations`, and `cargo xtask lint-doc-links` inside the worktree via `nix develop -c`.

**Tests:**

1. `record_too_many_resources_is_atomic`
   - **setup:** Create `Budget::default()` and admit `MAX_RESOURCES` (256) distinct paths `/schema/r0.json` through `/schema/r255.json` with `1` byte each (`resources == MAX_RESOURCES`, `total_bytes == MAX_RESOURCES as u64`, `seen.len() == MAX_RESOURCES`).
   - **action:** Call `budget.record(Path::new("/schema/extra.json"), 1)`, inspect internal fields, call `budget.record(Path::new("/schema/extra.json"), 1)` a second time, and then call `budget.record(Path::new("/schema/r0.json"), 1)`.
   - **assert:** First call matches `Err(SchemaError::TooManyResources { limit }) if limit == MAX_RESOURCES`; `!budget.seen.contains(Path::new("/schema/extra.json"))`; `budget.resources == MAX_RESOURCES`; `budget.total_bytes == MAX_RESOURCES as u64`; `budget.seen.len() == MAX_RESOURCES`; second call for `/schema/extra.json` again matches `Err(SchemaError::TooManyResources { limit }) if limit == MAX_RESOURCES`; call for already-admitted `/schema/r0.json` returns `Ok(())` with state unchanged.
   - **command:** `cargo test -p camel-json-schema --lib retriever::tests::record_too_many_resources_is_atomic`
   - **expected:** Fails before implementation (`extra.json` is prematurely inserted into `seen` and the repeated call returns `Ok(())`); passes after implementation.

2. `record_total_budget_exceeded_is_atomic_and_allows_subsequent_within_budget`
   - **setup:** Create `Budget::default()`. Admit `MAX_RESOURCES - 2` (254) distinct paths `/schema/r0.json` through `/schema/r253.json` with `1` byte each, then admit `/schema/r254.json` with `MAX_TOTAL_BYTES - (MAX_RESOURCES as u64 - 2) - 100` bytes so `resources == MAX_RESOURCES - 1` (255) and `total_bytes == MAX_TOTAL_BYTES - 100` (exactly 1 resource slot and 100 bytes remaining).
   - **action:** Call `budget.record(Path::new("/schema/too_big.json"), 101)`, inspect internal fields, repeat `budget.record(Path::new("/schema/too_big.json"), 101)`, and then call `budget.record(Path::new("/schema/fits.json"), 100)`.
   - **assert:** First call matches `Err(SchemaError::TotalBudgetExceeded { limit }) if limit == MAX_TOTAL_BYTES`; `!budget.seen.contains(Path::new("/schema/too_big.json"))`; `budget.resources == MAX_RESOURCES - 1`; `budget.total_bytes == MAX_TOTAL_BYTES - 100`; `budget.seen.len() == MAX_RESOURCES - 1`; repeated call for `/schema/too_big.json` again matches `Err(SchemaError::TotalBudgetExceeded { limit }) if limit == MAX_TOTAL_BYTES`; subsequent call for `/schema/fits.json` with `100` bytes returns `Ok(())`, setting `budget.resources == MAX_RESOURCES`, `budget.total_bytes == MAX_TOTAL_BYTES`, `budget.seen.contains(Path::new("/schema/fits.json"))`, and `!budget.seen.contains(Path::new("/schema/too_big.json"))`.
   - **command:** `cargo test -p camel-json-schema --lib retriever::tests::record_total_budget_exceeded_is_atomic_and_allows_subsequent_within_budget`
   - **expected:** Fails before implementation (`too_big.json` is inserted into `seen`, `resources` leaks to `MAX_RESOURCES`, repeated call returns `Ok(())`, and `/schema/fits.json` fails with `TooManyResources`); passes after implementation.

3. `record_byte_overflow_is_atomic`
   - **setup:** Create `Budget::default()` and admit `/schema/root.json` with `1` byte so `total_bytes == 1` (`total_bytes > 0`, ensuring `1u64.checked_add(u64::MAX)` hits the `None` overflow path rather than the `>` check) and `resources == 1`.
   - **action:** Call `budget.record(Path::new("/schema/overflow.json"), u64::MAX)`, inspect internal fields, repeat `budget.record(Path::new("/schema/overflow.json"), u64::MAX)`, and then call `budget.record(Path::new("/schema/ok.json"), 10)`.
   - **assert:** First call matches `Err(SchemaError::TotalBudgetExceeded { limit }) if limit == MAX_TOTAL_BYTES`; `!budget.seen.contains(Path::new("/schema/overflow.json"))`; `budget.resources == 1`; `budget.total_bytes == 1`; `budget.seen.len() == 1`; repeated call for `/schema/overflow.json` again matches `Err(SchemaError::TotalBudgetExceeded { limit }) if limit == MAX_TOTAL_BYTES`; subsequent call for `/schema/ok.json` with `10` bytes returns `Ok(())`, setting `budget.resources == 2`, `budget.total_bytes == 11`, and `budget.seen.contains(Path::new("/schema/ok.json"))`.
   - **command:** `cargo test -p camel-json-schema --lib retriever::tests::record_byte_overflow_is_atomic`
   - **expected:** Fails before implementation (`overflow.json` is inserted into `seen`, `resources` leaks to `2`, and the repeated call returns `Ok(())`); passes after implementation.

4. `record_both_limits_exceeded_reports_too_many_resources_without_mutation`
   - **setup:** Create `Budget::default()`. Admit `MAX_RESOURCES - 1` (255) distinct paths `/schema/r0.json` through `/schema/r254.json` with `1` byte each, then admit `/schema/r255.json` with `MAX_TOTAL_BYTES - (MAX_RESOURCES as u64 - 1)` bytes so the budget is simultaneously saturated on both caps (`resources == MAX_RESOURCES`, `total_bytes == MAX_TOTAL_BYTES`, `seen.len() == MAX_RESOURCES`).
   - **action:** Call `budget.record(Path::new("/schema/both_over.json"), 1)`, inspect internal fields, repeat `budget.record(Path::new("/schema/both_over.json"), 1)`, and then call `budget.record(Path::new("/schema/r0.json"), 1)` on the fully saturated budget.
   - **assert:** First call matches `Err(SchemaError::TooManyResources { limit }) if limit == MAX_RESOURCES`; `!budget.seen.contains(Path::new("/schema/both_over.json"))`; `budget.resources == MAX_RESOURCES`; `budget.total_bytes == MAX_TOTAL_BYTES`; `budget.seen.len() == MAX_RESOURCES`; repeated call for `/schema/both_over.json` again matches `Err(SchemaError::TooManyResources { limit }) if limit == MAX_RESOURCES`; call for already-admitted `/schema/r0.json` with `1` byte returns `Ok(())` without mutating `resources`, `total_bytes`, or `seen` (pinning deduplication before both the resource-count cap and the total-byte cap).
   - **command:** `cargo test -p camel-json-schema --lib retriever::tests::record_both_limits_exceeded_reports_too_many_resources_without_mutation`
   - **expected:** Fails before implementation (`both_over.json` is inserted into `seen` and the repeated call returns `Ok(())`); passes after implementation.

5. Existing `camel-json-schema` integration suite (all 15 preserved confinement scenarios)
   - **setup:** Workspace crate `camel-json-schema` with updated `retriever.rs` and `CONTEXT.md`.
   - **action:** Run `cargo test -p camel-json-schema`.
   - **assert:** All unit tests (including the 4 new `retriever::tests`) and all integration tests (`caps_and_formats`, `confined_refs`, `inline_and_drafts`, `workspace_pin`) pass with 0 failures.
   - **command:** `cargo test -p camel-json-schema`
   - **expected:** Existing integration tests pass before and after implementation; full suite passes after implementation.

**Acceptance:**
- `cargo test -p camel-json-schema` exits 0 with all 4 new unit tests in `retriever::tests` and all existing unit and integration tests passing.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-json-schema --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-unwrap`, `cargo xtask lint-context-citations`, and `cargo xtask lint-doc-links` exit 0.
- Public API of `camel-json-schema` (`lib.rs`, `error.rs`, constants) is untouched (`git diff --name-only` touches only `crates/camel-json-schema/src/retriever.rs` and `crates/camel-json-schema/CONTEXT.md` outside `openspec/`).

- [x] 1.1
