# Design: job-module-split

## Approach

Pure code motion inside `crates/camel-cli/src/commands/job/`, plus one
test-helper hardening. All findings below are probe-verified against
`f222af3de`.

### Size threshold (probe result)

No automated gate exists (grepped AGENTS.md, docs/, `scripts/xtask/src/`
— no size lint). The convention is documented practice: `tests.rs` and
`batch_drain_tests.rs` headers say "split out of ... for file-size
hygiene", bd `rc-w17ah` names ">1.1k lines", and `mod.rs` was reduced
2163→1838 for the same reason (a5adc0413). **Stated target: the split
files and the new modules < 1100 lines (the violation line), aiming
< 1000.**

### Move 1 — `document.rs` (1167) → `arg_type.rs` (new ~190)

Symbols moved (probe-verified locations; anchor by symbol, not line):
`JobArgType` enum + `impl render()` (~126-165),
`JobArgumentDeclaration` (~166-183), `JobArgumentDeclarations`
(~184-195... struct ends before `JobDocError`), `job_argument_declaration`
(~747-805), `parse_arg_type` (~807-845), `coerce_argument` (~847-861).
≈ 165 lines leave; `document.rs` lands ≈ 1000.

Module declaration: `job/mod.rs` gains the UNCONDITIONAL
`mod arg_type;` beside `mod document;` (production module, not
cfg(test)) — without it the `super::arg_type` imports do not resolve.

Wiring (keeps every import path stable — zero churn in consuming files):
- `document.rs`: `pub(crate) use super::arg_type::{JobArgType,
  JobArgumentDeclaration, JobArgumentDeclarations};` — re-exports make
  `document::JobArgType` and friends resolve exactly as before for
  `flags.rs` (L205/240/310), `flags_tests.rs` (L8),
  `help.rs` (L7), and `document_tests.rs` (10+ sites). None of those
  files is edited by this move (`help_tests.rs` is edited by Move 3
  only).
- `document.rs` also privately imports the two moved helpers its
  remaining code still calls: `coerce_argument` (callers:
  `normalize_job_args`, `resolve_job_args` — both stay) and
  `job_argument_declaration` (caller: `normalize_job_args`, L692).
  Both carry `pub(super)` visibility in `arg_type.rs`. A plain `use`
  keeps the call sites in `normalize_job_args` textually unchanged.
- `arg_type.rs`: `use super::document::JobDocError;` (needed by
  `job_argument_declaration` and the intra-doc links of
  `parse_arg_type`). Same-crate sibling import; no cycle problem. The
  moved `JobArgumentDeclarations` doc link to `resolve_job_args` is
  rewritten to `[`super::document::resolve_job_args`]` so it resolves
  from the new module.
- `parse_arg_type` stays private to `arg_type.rs` — its only caller,
  `job_argument_declaration`, moves with it.

Deliberately NOT moved: `is_argument_identifier`,
`RESERVED_ARGUMENT_NAMES`, `normalize_job_args`,
`validate_job_declarations_for_compile`, `resolve_job_args` — these are
document-normalization orchestration, not the type vocabulary.

### Move 2 — `tests.rs` (1820) → three family files

Probe-verified regions (symbol-anchored): shared harness from the
"jobargs Task 3.1 harness" banner through `read_report` (defs:
`job_test_binary` L23, `run_camel_job` L50, `write_job_fixture_config`
L56, `write_tap_route` L71, `read_report` L84; the first args test's
docs begin just below L95); `run_camel_job_env` + docs L784-806;
jobargs Task 3.1 subprocess family L89/96-585 (the first test's docs +
`#[test]` sit just above L96); pure phase-1 tail-capture section
L586-777 (incl. `mod batch_drain_tests` decl at L774-777); jobhelp
Task 1.3 family L778-1103; jobflags Task 1.5 phase-2 family L1104-1513
(the section comment at L1104 belongs to the binary family); pure
nested mods L1515-1780 (`exit_code_tests`, `report_tests`,
`shutdown_budget_tests`, `store_plan_tests`); pure duplicate-dirs test
L1782+.

New sibling files (declared in `job/mod.rs` under the existing
`#[cfg(test)]` block, matching the `document_tests.rs` convention):
- `args_execution_tests.rs` (~500): jobargs family incl. family helper
  `write_typed_canonical_job`.
- `help_execution_tests.rs` (~345): jobhelp family incl.
  `jobs_root_help_document`.
- `binary_execution_tests.rs` (~415): jobflags phase-2 family incl.
  `write_declared_name_job`, `write_declared_bool_job`.

A single merged `execution_tests.rs` was rejected: the subprocess mass
is ~1315 lines and would recreate the problem. Family-named files match
the existing sibling convention and each stays ≤ ~500.

Harness stays in `tests.rs` as `pub(super)`: `job_test_binary`,
`run_camel_job`, `run_camel_job_env`, `write_job_fixture_config`,
`write_tap_route`, `read_report`, `read_file_eventually`
(also used by `batch_drain_tests.rs` via `use super::*`), and
`write_jobs_root_document` (used by BOTH the help and binary families:
L858, 1165, 1287, 1501). Single-family fixture helpers move with their
family. New files import exactly what they use
(`use super::tests::{...}`) — no globs (lint-glob-imports). Sibling
`super::tests::` paths resolve: `mod tests;` is private to
`commands::job`, and the new modules are children of `commands::job`.

Test bodies move VERBATIM: only `//!` headers and `use` lines differ.
Test count and intent preserved; before/after counts recorded in the
park report. `tests.rs` lands ≈ 590.

### Move 3 — marker-helper hardening (`help_tests.rs`)

`marker_index` (L188) does `row.find("required").or_else(|| ...)` on
rows shaped `  {name}  {type}  required|optional  default=...`
(`render_argument_row`, help.rs L95-135: columns joined by two spaces,
enum members joined by bare commas). Three mis-anchor classes exist:
a type cell `enum[required,optional]`, a space-containing member
`enum[gold required tier]` (members are trim-only, so interior spaces
are legal), an argument literally NAMED `required`, and a
`default=required` value — plain substring search corrupts the
cross-row alignment assertions.

Hardening (anchor on the complete type cell — no substring scan of the
row at all): given `name`, locate the row via the existing
`  {name} ` prefix; skip the name cell and its padding (names are
grammar-restricted to `[A-Za-z_][A-Za-z0-9_]*`, no spaces); then
determine the END of the type cell exactly: if the type render starts
with `enum[`, scan to the MATCHING closing `]` (parse_arg_type forbids
`[`/`]` inside members, so no nesting), otherwise stop at the first
space (types are `string`/`int`/`bool` otherwise); skip the padding
after the type cell; the marker index is that offset, validated to
start with `required` or `optional` (panic with the row text if not —
render always emits one). Production `render_argument_row` is
untouched — this is test-side only.

New tests in `help_tests.rs` (exact positions, not just "found"):
- declarations with `JobArgType::Enum(vec!["required", "optional"])`
  in `required: true` and `required: false` rows — marker_index equals
  the exact column `2 + name_width + 2 + type_width + 2`, computed
  independently in the test from the declared interface;
- a declaration whose enum member CONTAINS spaces
  (`enum[gold required tier]`) — marker still lands on the marker
  column;
- an argument NAMED `required` (name cell itself is the word) — marker
  index points at the marker column, not the name cell;
- cross-row alignment (`help_type_column_aligns_across_rows`
  continuation) still holds with these rows present.

### Test verification (bin-required harness)

The subprocess harness requires a built `camel` binary;
`cargo test -p camel-cli --lib commands::job` alone does not build one
(the harness locates a prebuilt binary / `CARGO_BIN_EXE_camel`). Gate
sequencing: build first (`cargo build -p camel-cli` or the lane run
builds it), then run the `--lib commands::job` filter. The declared
lane row (`cargo test -p camel-cli --no-default-features --features
flavor-regular,exec --no-fail-fast`) builds and exercises the binary
and is the acceptance authority. The harness's documented run-filter
comment is updated to `commands::job` so it covers the new sibling
modules.

## Affected crates

- `camel-cli` only (`src/commands/job/`): `document.rs`, `tests.rs`,
  new `arg_type.rs` + three test modules, `mod.rs` (`mod arg_type;` +
  three `#[cfg(test)]` declarations), `help_tests.rs` (marker
  hardening + new tests). All other files in the crate untouched.

## Architecture boundaries

Control-plane CLI surface only; no runtime/DSL/component/data-plane
touch. No public API change (`pub(crate)` surface moves under a
re-export). Aligns with ADR-0091 new-code norms for the two new source
files (module-qualified calls, no globs).

## Specs

`skip_specs: true`. Verified: `openspec/specs/cli-jobs/spec.md`
("declared job arguments" and friends) and `job/spec.md` cover
production behavior; this change alters none (code motion + test-side
hardening). Precedent: four archived changes carry the same flag.

## Alternatives considered

- Single `execution_tests.rs` — rejected (≈1315 lines, recreates the
  violation).
- Move `JobDocError` into `arg_type.rs` — rejected: error enum is
  document-level; churns every diagnostic path for no size win.
- Regex crate — rejected: the std bracket-matched scan suffices; no
  new dependency in camel-cli.
- Also move `normalize_job_args` — rejected: it is document
  normalization orchestration; splitting it from
  `validate_job_declarations_for_compile` (which stays) would split one
  contract across two files.
