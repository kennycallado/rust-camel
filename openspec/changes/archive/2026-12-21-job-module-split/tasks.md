# Tasks: job-module-split

Single-phase, pure refactor + test hardening in
`crates/camel-cli/src/commands/job/`. All work in the mission worktree;
`cargo` commands run from the worktree root with
`CARGO_TARGET_DIR=/home/shared/tmp/job-module-split/target`. The
subprocess harness needs a built `camel` binary: run
`cargo build -p camel-cli` once before any `cargo test -p camel-cli
--lib commands::job` filter run (the filter does not build the bin).

## camel-cli / commands/job

### Task 1.1: Extract the argument-typing vocabulary into `arg_type.rs`

**Files:**
- `crates/camel-cli/src/commands/job/arg_type.rs` (new)
- `crates/camel-cli/src/commands/job/document.rs` (modified)
- `crates/camel-cli/src/commands/job/mod.rs` (modified)

**Steps:**
1. Create `arg_type.rs`: `//!` header describing the module as the
   job-argument typing vocabulary (type enum, declaration shapes, type
   grammar, coercion); `use std::collections::BTreeMap;` and
   `use super::document::JobDocError;`.
2. Move verbatim from `document.rs` (anchor by symbol): the `JobArgType`
   enum + its doc comment + `impl JobArgType { render }`;
   `JobArgumentDeclaration`; `JobArgumentDeclarations`; the private fn
   `parse_arg_type` + doc; the private fn `coerce_argument` + doc; the
   private fn `job_argument_declaration` + doc — the latter three with
   visibility changed to `pub(super)` for `coerce_argument` and
   `job_argument_declaration`, `parse_arg_type` stays private. In the
   moved `JobArgumentDeclarations` doc comment, rewrite the intra-doc
   link `[`resolve_job_args`]` to
   `[`super::document::resolve_job_args`]` so it resolves from the new
   module.
3. In `document.rs`: delete the six moved blocks; add
   `pub(crate) use super::arg_type::{JobArgType, JobArgumentDeclaration, JobArgumentDeclarations};`
   (keeps every existing `document::X` path in `flags.rs`,
   `flags_tests.rs`, `help.rs`, `help_tests.rs`, `document_tests.rs`
   resolving — those files are NOT edited) and
   `use super::arg_type::{coerce_argument, job_argument_declaration};`
   (callers `normalize_job_args` and `resolve_job_args` stay; call
   sites keep their text).
4. In `mod.rs`: add the unconditional `mod arg_type;` directly beside
   `mod document;` (production module, NOT `#[cfg(test)]`).
5. Run `cargo build -p camel-cli`, then
   `cargo test -p camel-cli --lib commands::job` — all existing job
   suites green with zero test-file edits.

**Tests:** (verification of unchanged behavior — existing suites, no
new tests in this task)
- `valid_one_shot_parses` (existing, `document_tests.rs`): unchanged
  file → suite green → asserts the re-export kept `document::` paths
  resolving for the test module.
- `lower_bool_bare_and_negated` (existing, `flags_tests.rs`):
  unchanged file → suite green → asserts `flags.rs` compiles against
  the re-export (`document::JobArgType`).
- `help_renders_declared_type_per_argument` (existing,
  `help_tests.rs`): unchanged in this task → suite green (this file is
  edited by Task 1.5 only).
- command: `cargo test -p camel-cli --lib commands::job` (bin pre-built)
- expected: green after the move; before the move this task's delete-
  without-add state does not compile (compile is the guard, not a red
  test).

**Acceptance:**
- `wc -l crates/camel-cli/src/commands/job/document.rs` < 1100
  (expected ≈ 1000); `arg_type.rs` exists.
- `git diff --stat` shows zero changes in `crates/camel-cli/src/commands/job/flags.rs`,
  `flags_tests.rs`, `help.rs`, `help_tests.rs`, `document_tests.rs`.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo test -p camel-cli --lib commands::job` green.

- [x] 1.1

### Task 1.2: Split the jobargs subprocess family into `args_execution_tests.rs`

**Files:**
- `crates/camel-cli/src/commands/job/args_execution_tests.rs` (new)
- `crates/camel-cli/src/commands/job/tests.rs` (modified)
- `crates/camel-cli/src/commands/job/mod.rs` (modified)

**Steps:**
1. In `tests.rs`, change the shared harness fns to `pub(super)`:
   `job_test_binary`, `run_camel_job`, `run_camel_job_env`,
   `write_job_fixture_config`, `write_tap_route`, `read_report`,
   `read_file_eventually`, `write_jobs_root_document`. Update the
   harness banner comment's documented run-filter to
   `cargo test -p camel-cli --lib commands::job` (covers the new
   sibling modules) and note the bin-build prerequisite.
2. Create `args_execution_tests.rs`: `//!` header citing the jobargs
   Task 3.1 subprocess family; explicit imports only (no globs) —
   `use super::tests::{read_file_eventually, read_report,
   run_camel_job, write_job_fixture_config, write_tap_route};` plus
   exactly the item imports the moved bodies reference (prune or add
   by compiler/clippy error, never by guessing).
3. Move VERBATIM from `tests.rs` (jobargs Task 3.1 section, first test
   docs just above L96 through the section end before the "jobflags
   Task 1.2" banner) EXCEPT `read_file_eventually` (L509-520): leave
   `read_file_eventually` in tests.rs — move its def up into the
   shared-harness section, excluding it from the family range
   (batch_drain_tests.rs reaches it through the `#[path]` child's
   `use super::*`). The remaining range: the helper
   `write_typed_canonical_job` and the 8 tests
   `declared_args_validate_before_boot`,
   `declared_defaults_and_explicit_values`,
   `declared_arg_is_not_implicit_header`,
   `declared_args_interpolate_all_field_positions`,
   `typed_args_interpolate_canonical_forms_all_fields`,
   `typed_coercion_failure_exits_2_before_boot`,
   `untyped_document_behavior_unchanged`,
   `batch_typed_arg_coerces_and_drains`. Test bodies byte-identical;
   only the `//!` header and `use` lines are new.
4. In `mod.rs`: add `#[cfg(test)] mod args_execution_tests;` beside the
   existing test-module declarations.
5. Capture the test count for the 8 moved tests before and after
   (`cargo test -p camel-cli --lib commands::job -- --list`) and record
   it in the task report.

**Tests:** (moved verbatim — names and intent unchanged)
- `declared_args_validate_before_boot`: tempdir + `write_job_fixture_config` + undeclared `--other x` → `run_camel_job` → exit 2, stderr names the undeclared flag.
- `typed_args_interpolate_canonical_forms_all_fields`: `write_typed_canonical_job` + `run_camel_job job.job.yaml --no-verbose --target direct:out --count 007` → report asserts `out-n=7` (canonical int), `v=false` (negated bool), and the `tier` header verbatim.
- `batch_typed_arg_coerces_and_drains`: typed batch job + `run_camel_job --batch_id 007` → drain completes, tagged.txt carries `7` not `007`.
- command: `cargo test -p camel-cli --lib commands::job` (bin pre-built)
- expected: green after the move; `-- --list` shows the same 8 test
  names under `commands::job::args_execution_tests`.

**Acceptance:**
- All 8 test names present post-move; total job test count unchanged
  from pre-split baseline (recorded in the task report).
- `git diff` on `crates/camel-cli/src/commands/job/tests.rs` shows only
  deletions of moved regions, the `pub(super)`/banner edits, and the
  allowed relocation of `read_file_eventually` into the harness
  section; `args_execution_tests.rs` bodies match the deleted lines
  (pure motion).
- `cargo fmt --check --all` and `cargo clippy -p camel-cli
  --all-targets -- -D warnings` exit 0.
- `wc -l crates/camel-cli/src/commands/job/args_execution_tests.rs` < 1100; tests.rs is intermediate
  (~1300) after this task alone — its final < 1100 gate is checked in
  Task 1.6.

- [x] 1.2

### Task 1.3: Split the jobhelp family into `help_execution_tests.rs`

**Files:**
- `crates/camel-cli/src/commands/job/help_execution_tests.rs` (new)
- `crates/camel-cli/src/commands/job/tests.rs` (modified)
- `crates/camel-cli/src/commands/job/mod.rs` (modified)

**Steps:**
1. Create `help_execution_tests.rs`: `//!` header citing jobhelp Task
   1.3; explicit imports — `use super::tests::{run_camel_job,
   run_camel_job_env, write_job_fixture_config, write_jobs_root_document,
   write_tap_route};` (no `read_report` — none of the help tests uses
   it) plus exactly the item imports the moved bodies reference.
2. Move VERBATIM from `tests.rs` (jobhelp Task 1.3 section: the
   `--help` wiring banner through just before the "jobflags Task 1.5"
   banner): the helper `jobs_root_help_document` and the 8 tests
   `help_with_name_renders_declared_interface`,
   `help_with_name_reports_required_args_without_pairs`,
   `help_no_args_block_prints_no_arguments`,
   `help_writes_no_report_and_boots_nothing`,
   `help_unknown_name_fails_loud`, `help_malformed_document_fails_loud`,
   `help_without_name_prints_usage`, `help_short_flag_behaves_like_long`.
   `write_jobs_root_document` and `run_camel_job_env` STAY in
   `tests.rs` (cross-family harness — the binary family uses both).
3. In `mod.rs`: add `#[cfg(test)] mod help_execution_tests;`.
4. Record the 8 test names via `-- --list` before/after.

**Tests:** (moved verbatim)
- `help_with_name_reports_required_args_without_pairs`: jobs-root doc with a required-arg job + `run_camel_job <name> --help` → exit 0, stdout renders the declared interface preserving the raw `${arg:target}` token (no pairs supplied; the no-report/no-boot aspect is a separate test).
- `help_writes_no_report_and_boots_nothing`: help path runs → no report file written, nothing boots.
- `help_short_flag_behaves_like_long`: `-h` vs `--help` → identical stdout and exit codes.
- command: `cargo test -p camel-cli --lib commands::job` (bin pre-built)
- expected: green after the move; same 8 names under
  `commands::job::help_execution_tests`.

**Acceptance:**
- Same 8 test names post-move; total job test count unchanged.
- `tests.rs` diff is pure motion; no glob imports introduced.
- fmt + clippy clean; `wc -l crates/camel-cli/src/commands/job/tests.rs` < 1100 (expected ≈ 950 after
  this task).

- [x] 1.3

### Task 1.4: Split the jobflags phase-2 family into `binary_execution_tests.rs`

**Files:**
- `crates/camel-cli/src/commands/job/binary_execution_tests.rs` (new)
- `crates/camel-cli/src/commands/job/tests.rs` (modified)
- `crates/camel-cli/src/commands/job/mod.rs` (modified)

**Steps:**
1. Create `binary_execution_tests.rs`: `//!` header citing jobflags
   Task 1.5 (phase-2 `run_job` wiring); explicit imports —
   `use super::tests::{read_report, run_camel_job, run_camel_job_env,
   write_job_fixture_config, write_jobs_root_document,
   write_tap_route};` plus exactly the item imports the moved bodies
   reference.
2. Move VERBATIM from `tests.rs` (jobflags Task 1.5 banner L1104
   through the last `binary_*` test before the `mod exit_code_tests {`
   line): helpers `write_declared_name_job`, `write_declared_bool_job`
   and the 8 tests `binary_bare_name_with_dynamic_flag`,
   `binary_bool_spellings_end_to_end`, `binary_bool_value_form_rejected`,
   `binary_dynamic_on_legacy_document_errors`,
   `binary_tail_help_recovered`, `binary_tail_report_recovered`,
   `binary_tail_config_selects_jobs_root`,
   `binary_reserved_name_help_rejected`.
3. In `mod.rs`: add `#[cfg(test)] mod binary_execution_tests;`.
4. In `tests.rs`: update the `//!` module header to the remaining scope
   (shared subprocess harness, phase-1 tail capture, exit-code /
   report / shutdown-budget / store-plan unit tests, duplicate-dirs
   regression). Import pruning targets ONLY names the compiler flags
   as unused: the L5 `use super::{JobArgs, jobs_roots,
   resolve_job_path, run_job};` line STAYS INTACT — `run_job` has no
   direct call in tests.rs but is resolved by the `#[path]` child
   `batch_drain_tests.rs` through tests.rs's binding, `JobArgs` via
   `job_of`, and `jobs_roots`/`resolve_job_path` via the
   duplicate-dirs test.
5. Record the 8 test names via `-- --list` before/after.

**Tests:** (moved verbatim)
- `binary_bool_spellings_end_to_end`: declared bool job → bare `--verbose`, negated `--no-verbose`, and omitted forms → each canonical spelling lands in the report/tagged output as declared.
- `binary_tail_config_selects_jobs_root`: tail `--config` pointing at an alternate jobs root → the alternate root's job resolves and runs.
- command: `cargo test -p camel-cli --lib commands::job` (bin pre-built)
- expected: green after the move; same 8 names under
  `commands::job::binary_execution_tests`.

**Acceptance:**
- Same 8 test names post-move; total job test count unchanged:
  24 tests moved 1:1 across Tasks 1.2-1.4, net 0 (Task 1.6 records the
  final count = pre-split baseline + 3 new marker tests).
- `wc -l crates/camel-cli/src/commands/job/tests.rs` < 1100
  (expected ≈ 590) and
  `wc -l crates/camel-cli/src/commands/job/binary_execution_tests.rs` < 1100.
- fmt + clippy clean; `tests.rs` diff is pure motion + header/import
  cleanup.

- [x] 1.4

### Task 1.5: Harden `marker_index` and add required/optional enum-member tests

**Files:**
- `crates/camel-cli/src/commands/job/help_tests.rs` (modified)

**Steps:**
1. Rewrite `marker_index(rendered, name)`: keep the existing row
   lookup (`  {name} ` prefix via `lines().find()`); then determine
   the marker column WITHOUT substring-scanning the row: skip the name
   cell and its padding (names are grammar-restricted, no spaces);
   detect the type render — if it starts with `enum[`, scan to the
   MATCHING closing `]` (parse_arg_type forbids `[`/`]` inside
   members, so a single depth check suffices), otherwise stop at the
   first space; skip the padding run after the type cell; validate the
   remaining text starts with `required` or `optional` and return that
   offset; panic with the row text otherwise (render always emits a
   marker). Update the doc comment to describe the type-cell anchor.
2. Add test `marker_helper_anchors_past_enum_members_named_required_or_optional`:
   declarations with `JobArgType::Enum(vec!["required", "optional"])`
   — one `required: true` row and one `required: false` row → render
   via `render_job_help` → `marker_index` equals the exact column
   `2 + name_width + 2 + type_width + 2` computed independently in the
   test from the declared interface, for BOTH rows.
3. Add test `marker_helper_handles_space_containing_enum_member`: a
   declaration with `JobArgType::Enum(vec!["gold required tier"])`,
   `required: true` → `marker_index` lands on the marker column, not
   inside the type cell.
4. Add test `marker_helper_ignores_argument_named_required`: an
   argument literally NAMED `required` (legal — not in
   RESERVED_ARGUMENT_NAMES) with `required: true`, type `string` →
   `marker_index` equals the exact marker column (the name cell
   occurrence of the word is ignored).
5. Extend `help_type_column_aligns_across_rows` IN PLACE (no new test
   id): assert markers align across rows where one row's type is
   `enum[required,optional]` and another's is `string`.
6. Run `cargo test -p camel-cli --lib commands::job::help_tests` —
   these are pure render tests (no bin needed).

**Tests:** (new — names above; executable specs in steps 2-5)
- `marker_helper_anchors_past_enum_members_named_required_or_optional`: setup BTreeMap entries with the enum-typed declarations → render → assert both marker_index values == the independently computed column.
- `marker_helper_handles_space_containing_enum_member`: setup `enum[gold required tier]` declaration → render → assert marker_index == marker column (type-cell interior ignored).
- `marker_helper_ignores_argument_named_required`: setup arg named `required` → render → assert marker_index == marker column, not the name-cell offset.
- command: `cargo test -p camel-cli --lib commands::job::help_tests`
- expected: red against the old `row.find` implementation for tests 2-4
  (old helper mis-anchors), green after the hardening.

**Acceptance:**
- `cargo test -p camel-cli --lib commands::job::help_tests` green with
  the 3 new tests present.
- No substring `find("required")` remains in `marker_index`.
- fmt + clippy clean.

- [x] 1.5

### Task 1.6: Full local verification battery and size report

**Files:**
- none (verification only)

**Steps:**
1. `cargo build -p camel-cli` (bin for the harness).
2. `cargo test -p camel-cli --lib commands::job` — full filtered suite.
3. `cargo test -p camel-cli --no-default-features --features
   flavor-regular,exec --no-fail-fast` (the declared lane row; builds
   and exercises the binary — acceptance authority).
4. `cargo clippy -p camel-cli --all-targets -- -D warnings`, then the
   flavor variant: `cargo clippy -p camel-cli --no-default-features
   --features flavor-regular,exec --all-targets -- -D warnings` (both
   match the AGENTS.md clippy gate for camel-cli).
5. `cargo fmt --check --all`.
6. Record `wc -l` for `crates/camel-cli/src/commands/job/document.rs`,
    `tests.rs`, `arg_type.rs`, `args_execution_tests.rs`,
   `binary_execution_tests.rs`, `help_tests.rs`, `mod.rs` in the task
   report; capture final `cargo test -p camel-cli --lib commands::job
   -- --list` test count.

**Tests:** (verification battery — no new tests)
- lane row green; filtered job suite green; count matches pre-split
  baseline + 3 new marker tests.
- command: the five commands above
- expected: all exit 0.

**Acceptance:**
- All gate commands (steps 1-5, both clippy variants) exit 0.
- `document.rs` and `tests.rs` each < 1100 lines (target < 1000);
  every new module < 1100.
- Line counts and test count recorded for the park report.

- [x] 1.6
