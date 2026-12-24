# Proposal: json-schema-budget-atomic

## Why

In `crates/camel-json-schema/src/retriever.rs`, `Budget::record` mutates its internal state before checking the per-compilation resource budget caps (ADR-0100):

1. It inserts `canonical_path` into `self.seen` before checking `MAX_RESOURCES` and `MAX_TOTAL_BYTES`.
2. It updates `self.resources` before checking `MAX_TOTAL_BYTES`.

Because these mutations happen before validation completes, `Budget::record` is not atomic on error:

- A path rejected with `SchemaError::TooManyResources` remains in `self.seen`, so a second `record()` call for that same path returns `Ok(())`.
- A path rejected with `SchemaError::TotalBudgetExceeded` remains in `self.seen` and permanently leaks `+1` into `self.resources`, so a repeated `record()` call returns `Ok(())` and a subsequent within-budget resource can spuriously hit `TooManyResources`.

Tracked by bd issue `rc-jsju5`.

## What Changes

**Included:**

- Make `Budget::record` in `crates/camel-json-schema/src/retriever.rs` atomic on rejection: check `self.seen.contains(canonical_path)` first, validate both `MAX_RESOURCES` and `MAX_TOTAL_BYTES` with checked arithmetic without mutating state, and commit `self.seen`, `self.resources`, and `self.total_bytes` only after all checks pass.
- Add unit tests in `crates/camel-json-schema/src/retriever.rs` pinning rejection atomicity, repeated-call rejection, checked-arithmetic overflow handling, cap-check precedence, and subsequent within-budget admission.
- Update `crates/camel-json-schema/CONTEXT.md` (`## Resource budgets`) with one sentence stating that rejected admissions leave the resource budget unchanged.

**Excluded:**

- No changes to public APIs, constants (`MAX_FILE_BYTES`, `MAX_RESOURCES`, `MAX_TOTAL_BYTES`), or `SchemaError` variants and display strings.
- No changes to `resolve_confined` confinement checks, `ConfinedFileRetriever` error capture, or downstream consumer crates (`camel-component-validator`, `camel-processor`, `camel-component-mcp`, `camel-component-mock`).
- No ADR-0100 amendment (ADR-0100 already mandates fail-closed caps; this fixes an invariant violation in the implementation).

## Affected Crates

- `camel-json-schema`: atomic `Budget::record` implementation, unit tests, and `CONTEXT.md` note.

## Acceptance criteria

- `Budget::record` checks `self.seen.contains(canonical_path)` and validates both `MAX_RESOURCES` and `MAX_TOTAL_BYTES` using checked arithmetic before mutating `self.seen`, `self.resources`, or `self.total_bytes`.
- Unit tests in `camel-json-schema` verify:
  1. A path rejected with `SchemaError::TooManyResources` is not inserted into `seen`, leaves `resources` and `total_bytes` unchanged, fails again with `TooManyResources` on repeat, and leaves already-admitted paths returning `Ok(())`.
  2. A path rejected with `SchemaError::TotalBudgetExceeded` (including `u64` checked-addition overflow) leaves `seen`, `resources`, and `total_bytes` unchanged and fails again with `TotalBudgetExceeded` on repeat.
  3. After a `TotalBudgetExceeded` rejection at `MAX_RESOURCES - 1` resources, a subsequent distinct within-budget path succeeds into the remaining resource slot and byte capacity.
  4. When both caps would be exceeded, `TooManyResources` is returned without mutating state.
- `cargo test -p camel-json-schema` passes and all quality gates pass.

## Risk budget

- **Acceptable:** Minimal internal refactor inside `Budget::record` (crate-private `pub(crate)` struct in `retriever.rs`); one fewer `PathBuf` allocation on already-seen and rejected paths.
- **Out of bounds:** Changing cap constants, altering error text or variants, changing `ConfinedFileRetriever` locking or parse-error accounting, or modifying crates outside `camel-json-schema`.
