# Design: camel-test-failure-expect-extract

## Approach

Extract the `expectFailure`-exclusive block of
`crates/camel-cli/src/commands/test/runner.rs` (1090 lines) into a sibling
module `expect_failure.rs`, wired with the `#[path]` pattern already used by
`document.rs` (lines 1120-1128: `#[path = "document_error.rs"]
mod document_error;` etc., followed by `pub use`/`use` re-wiring). This is a
pure move: docs, comments, and function bodies stay byte-identical; the only
edits to `runner.rs` are the mod wiring, one `use` line, and dropping one
now-unused import.

### Audit — exact item list

Verified by reading `runner.rs` at base `9a61907ec`:

**Moved to `expect_failure.rs` (expectFailure-exclusive):**

1. `is_harness_fault(err: &CamelError) -> bool` — lines 77-103 (doc comment
   77-90 + body 91-103). Sole call site: `run_phases` line 918, inside the
   `DeliveryError::Route` arm gated on `doc.expect_failure`. No other
   reference in the workspace (verified by grep: only `runner_tests.rs`
   test assertions, which resolve through `use super::*` — see "Import
   ripple").
2. `evaluate_failure_expectation(expect: &ExpectFailureDoc, error_text:
   &str) -> EndpointResult` — lines 523-551 (doc 523-526 + body 527-551).
   Sole call site: `run_phases` line 920, same `Route` arm. Pure function,
   no state.

**Stays in `runner.rs` (shared / non-exclusive), with rationale:**

- `DeliveryError` enum (lines 66-75): constructed by `deliver_input`
  (lines 280-347) for every input delivery — the `Harness` variant and the
  startup-retry logic are non-`expectFailure` behaviour; only the `Route`
  variant's consumption intersects `expectFailure` eligibility. Moving it
  would force `pub(super)` variant construction across the boundary for code
  that stays put — ripple without cohesion gain.
- The inline "<failure> delivery succeeded" row (`run_phases` lines
  934-945): inline in `run_phases`; wrapping it into a helper is a
  restructure, not a pure move.
- `settle_failure_result`, `set_expectations`, `evaluate_endpoint`,
  `evaluate_reply_expectation`, `evaluate_sequence`: general expectation /
  settle machinery, not `expectFailure`-tied.
- `runner_tests.rs` (644 lines): stays where it is, wired from `runner.rs`
  bottom (`#[path = "runner_tests.rs"] mod runner_tests;`, lines 1089-1090) —
  same wiring class as `document.rs` hosting its own test sibling.
  `runner_tests.rs:355,375-382` calls `is_harness_fault` directly; these call
  sites stay byte-identical (see "Import ripple").

**Sibling-module pattern** (`document.rs` precedent): child modules are
declared at the parent's bottom with `#[path]`, then re-wired with plain
`use` bindings (`document.rs:1130-1134`). Applied to `runner.rs` bottom —
the new module and its private imports go BEFORE the `#[cfg(test)]` test
sibling wiring (`runner.rs:1088-1090`), which stays intact:

```rust
#[path = "expect_failure.rs"]
mod expect_failure;

use expect_failure::{evaluate_failure_expectation, is_harness_fault};

#[cfg(test)]
#[path = "runner_tests.rs"]
mod runner_tests;
```

Note: the new module itself is NOT `#[cfg(test)]` — both moved functions
run in the normal delivery path (`run_phases`), not only under test.

**Naming-collision note:** `document_tests/expect_failure.rs` already exists
as `document_tests::expect_failure` (document-level `expectFailure` schema
tests). The new `runner::expect_failure` is a different module in a different
subtree — no conflict; both keep their names.

### Import ripple (complete)

- `runner.rs` line 30: remove `ExpectFailureDoc` from the
  `use super::document::{...}` list — after the move, `runner.rs` no longer
  names the type (it only reads the `doc.expect_failure` field).
  `runner_tests.rs` does not name the type (verified by grep).
- `expect_failure.rs` imports: `use camel_api::{Body, CamelError};`,
  `use super::EndpointResult;` (already `pub` in `runner.rs`),
  `use crate::commands::test::document::ExpectFailureDoc;` (`pub struct` at
  `document.rs:261`, `pub mod document` at `test.rs:30` — reachable).
- The `use expect_failure::{evaluate_failure_expectation, is_harness_fault};`
  bindings are private in `runner`, hence visible to its descendant
  `runner_tests`; its existing `use super::*;` glob picks them up, so
  `runner_tests.rs` needs zero edits.
- `run_phases` call sites (lines 918, 920) stay byte-identical — the names
  remain in `runner.rs` scope through the new `use`.
- Visibility: both moved functions become `pub(super)` (visible within
  `runner` and its descendants). No `pub(crate)` needed — nothing outside
  `runner` uses them (verified by grep across the crate).
- No new dependencies; `Body` and `CamelError` remain used in `runner.rs`
  (`deliver_input`, `DeliveryError::Route`), so its `camel_api` import list
  is unchanged.

### Line-count projection

Moved: 56 source lines (2 doc-comment+fn blocks). Added to `runner.rs`:
5 lines (mod wiring + use). `expect_failure.rs` ≈ 70 lines incl. module
header and imports. `runner.rs`: 1090 → ≈ 1039 — a 51-line reduction, NOT
back under 1k. The mission goal is the extraction itself (the new file
stays far under every size/lint threshold); reaching sub-1k in `runner.rs`
would require further extractions, which are out of scope for rc-pqnys.

### Retained intra-doc link

`DeliveryError`'s doc comment (line 68) links to [`is_harness_fault`]. After
the move, the private `use expect_failure::{..., is_harness_fault};` keeps
the name in scope in `runner.rs`, so the rustdoc link still resolves — no
doc-comment edit needed.

## Affected crates

- camel-cli: extraction inside `src/commands/test/`; no public API change
  (both moved items are module-private today, `pub(super)` after).

## Architecture boundaries

None crossed: the move stays inside camel-cli's `commands::test` module.
Runtime / DSL / Components / Services layers untouched; no `camel-api` or
`camel-core` change. `document.rs` siblings untouched.

## Alternatives considered

- **Move `DeliveryError` too** (order's initial member list): rejected by the
  read-back audit — it is constructed by the shared delivery path
  (`deliver_input`) and its `Harness` arm is non-`expectFailure` behaviour;
  moving it adds cross-module visibility churn for shared code.
- **Extract the whole `Route` arm of `run_phases` into the new module**:
  rejected — restructuring call-site control flow is not a pure move.
- **Split `runner.rs` further** (delivery / settle / evaluation): out of
  scope for rc-pqnys; the mission is the `expectFailure` block only.

## Spec impact

Pure refactor with zero behaviour change: identical error strings, row
labels (`<failure>`), verdict classes, and test semantics.
`skip_specs: true` in `.openspec.yaml` — no requirement, scenario, or
capability surface changes; no docs affected.
