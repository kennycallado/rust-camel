# Design: json-schema-budget-atomic

## Approach

`Budget` (`crates/camel-json-schema/src/retriever.rs`) enforces the per-compilation resource budget defined by ADR-0100 (`MAX_RESOURCES = 256`, `MAX_TOTAL_BYTES = 32 MiB`). Its `record(&mut self, canonical_path: &Path, bytes: u64) -> Result<(), SchemaError>` method currently performs two premature mutations:

1. `self.seen.insert(canonical_path.to_path_buf())` runs before either cap check.
2. `self.resources = resources` runs before the `MAX_TOTAL_BYTES` check.

Refactor `Budget::record` into a validate-then-commit sequence:

1. **Deduplication check (read-only):**
   ```rust
   if self.seen.contains(canonical_path) {
       return Ok(());
   }
   ```
   `HashSet<PathBuf>::contains` accepts `&Path` via `Borrow<Path>`, avoiding a `PathBuf` allocation when a canonical path was already admitted or will be rejected. Already-admitted paths remain free even when `resources == MAX_RESOURCES` or `total_bytes == MAX_TOTAL_BYTES`.
2. **Resource-count validation (no mutation):**
   Compute `let resources = self.resources.checked_add(1).ok_or(SchemaError::TooManyResources { limit: MAX_RESOURCES })?;` and reject with `SchemaError::TooManyResources { limit: MAX_RESOURCES }` when `resources > MAX_RESOURCES`. Checking the resource count first preserves the existing error precedence when a candidate path would exceed both limits.
3. **Total-byte validation (no mutation):**
   Compute `let total_bytes = self.total_bytes.checked_add(bytes).ok_or(SchemaError::TotalBudgetExceeded { limit: MAX_TOTAL_BYTES })?;` and reject with `SchemaError::TotalBudgetExceeded { limit: MAX_TOTAL_BYTES }` when `total_bytes > MAX_TOTAL_BYTES`. Checked arithmetic prevents `u64` wraparound from bypassing `MAX_TOTAL_BYTES`.
4. **Atomic commit:**
   Only after both checks succeed, mutate all three fields together:
   ```rust
   self.seen.insert(canonical_path.to_path_buf());
   self.resources = resources;
   self.total_bytes = total_bytes;
   Ok(())
   ```
   Because none of these three statements can fail (apart from process-level OOM), `Budget` preserves strong exception safety: every `Err(_)` leaves `(self.seen, self.resources, self.total_bytes)` identical to its pre-call state.

Update `Budget::record`'s rustdoc comment and add one sentence in `crates/camel-json-schema/CONTEXT.md` (`## Resource budgets`) recording that rejected admissions leave the resource budget unchanged.

### Unit test plan

Add a `#[cfg(test)] mod tests` module in `crates/camel-json-schema/src/retriever.rs` directly testing `Budget::record` and inspecting `budget.seen`, `budget.resources`, and `budget.total_bytes`:

1. `record_too_many_resources_is_atomic`: fill budget to `MAX_RESOURCES`, attempt a new path, verify `Err(SchemaError::TooManyResources { limit: MAX_RESOURCES })`, verify `seen` does not contain it and `resources`/`total_bytes` are unchanged, repeat the exact call and verify it still returns `Err(TooManyResources)`, and verify an already-admitted path still returns `Ok(())`.
2. `record_total_budget_exceeded_is_atomic_and_allows_subsequent_within_budget`: fill budget to `MAX_RESOURCES - 1` resources leaving exact byte headroom (e.g., 100 bytes), attempt a new path of `101` bytes, verify `Err(SchemaError::TotalBudgetExceeded { limit: MAX_TOTAL_BYTES })`, verify `seen` does not contain it and `resources == MAX_RESOURCES - 1` with `total_bytes` unchanged, repeat the call and verify it still returns `Err(TotalBudgetExceeded)`, then admit a distinct new path of `100` bytes and verify `Ok(())`, `resources == MAX_RESOURCES`, and `total_bytes == MAX_TOTAL_BYTES`.
3. `record_byte_overflow_is_atomic`: on a non-empty budget, attempt a new path with `u64::MAX` bytes, verify `Err(SchemaError::TotalBudgetExceeded { limit: MAX_TOTAL_BYTES })`, verify state is unchanged, repeat fails with `TotalBudgetExceeded`, and a subsequent within-budget path succeeds.
4. `record_both_limits_exceeded_reports_too_many_resources_without_mutation`: on a budget at `MAX_RESOURCES` and `MAX_TOTAL_BYTES`, attempt a new path with non-zero bytes, verify `Err(SchemaError::TooManyResources { limit: MAX_RESOURCES })`, verify state is unchanged, and repeat fails identically.

## Affected crates

- `camel-json-schema`: `crates/camel-json-schema/src/retriever.rs` (`Budget::record` + unit tests), `crates/camel-json-schema/CONTEXT.md` (contract note).

## Architecture boundaries

`camel-json-schema` is a runtime-free leaf crate with zero `camel-*` dependencies (ADR-0100). Schema compilation runs at route/component configuration load time, not on the per-exchange data plane (ADR-0032, ADR-0033). This fix is strictly internal to `Budget::record` inside `retriever.rs` and does not cross or alter any boundary with Runtime, DSL, Components, Services, Languages, or Functions.

## Alternatives considered

- **Rollback on error (`self.seen.remove(...)`, `self.resources -= 1`):** Rejected. Mutate-then-undo is error-prone when future checks are added and allocates a `PathBuf` on every rejected path. Validate-then-commit is simpler, allocation-free on rejection, and trivially atomic.
- **Replacing `Budget` fields with an immutable snapshot struct swapped on commit:** Rejected as unnecessary indirection; `Budget` only holds three private fields updated in three consecutive lines at the end of `record`.
- **Returning early before `read_limited` using a pre-read check:** Out of scope. Per-file bounded reads (`read_limited`) intentionally avoid metadata-only size checks (ADR-0100), and deduplication + budget admission stay coupled to the verified bytes read from the open file handle.
