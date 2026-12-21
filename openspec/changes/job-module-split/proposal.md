# Proposal: job-module-split

## Why

`crates/camel-cli/src/commands/job/document.rs` (1167 lines) and
`crates/camel-cli/src/commands/job/tests.rs` (1820 lines) exceed the
project's file-size hygiene convention (~1.1k lines per source file; bd
`rc-w17ah`). The convention has no automated gate but is established
practice: `tests.rs`, `batch_drain_tests.rs`, and the `*_tests.rs`
siblings all carry "split out of ... for file-size hygiene" headers, and
`mod.rs` was just reduced the same way (2163→1838, landed as
`a5adc0413`). Oversized files slow review, navigation, and merge
conflict avoidance in the busiest CLI module.

## What Changes

Single crate (`camel-cli`), pure refactor + test hardening. No
production behavior change.

1. **`arg_type.rs` (new, ~190 lines)** — extract the job-argument
   typing vocabulary from `document.rs`: `JobArgType` (+ `render()`),
   `JobArgumentDeclaration`, `JobArgumentDeclarations`,
   `job_argument_declaration`, `parse_arg_type`, `coerce_argument`.
   `document.rs` re-exports the three types, so every existing
   `document::JobArgType`-style path (flags.rs, flags_tests.rs, help.rs,
   help_tests.rs, document_tests.rs) keeps resolving unchanged.
2. **tests.rs split (3 new files)** — move the subprocess execution
   families out of `tests.rs`, consistent with the existing
   `document_tests.rs`/`flags_tests.rs` sibling convention:
   `args_execution_tests.rs` (jobargs Task 3.1 family),
   `help_execution_tests.rs` (jobhelp Task 1.3 family),
   `binary_execution_tests.rs` (jobflags Task 1.5 phase-2 family).
   The shared subprocess harness stays in `tests.rs` as `pub(super)`
   helpers (it is also glob-imported by the nested
   `batch_drain_tests` module). Test bodies move verbatim.
3. **Help-marker helper hardening** — `marker_index` in `help_tests.rs`
   uses plain `row.find("required")`; a type column rendering
   `enum[required,optional]` (or a space-containing member, or an
   argument named `required`) mis-anchors the search. Harden it to
   anchor on the complete type cell (bracket-matched for `enum[...]`)
   and add tests with enum members literally named `required` and
   `optional`, asserting exact marker columns.

Scope of the size criterion: `document.rs`, `tests.rs`, and the new
modules. `mod.rs` is edited to add the unconditional production
declaration `mod arg_type;` plus the three `#[cfg(test)]` module
declarations, and `help_tests.rs` for the marker hardening — all
edits are in scope and expected; `mod.rs`'s own size reduction
(1838 lines, separate already-landed effort a5adc0413) and any
production semantic change stay out of bounds.

## Acceptance criteria

- `document.rs` and `tests.rs` are below the project size threshold
  (< 1100 lines; target < 1000). Resulting counts reported.
- camel-cli tests, fmt, and clippy pass (`cargo test -p camel-cli
  --lib commands::job`, lane row, clippy `-D warnings`, fmt).
- Help marker parsing handles enum members named `required` or
  `optional` (new tests in `help_tests.rs`).
- Test count and intent preserved (moved, not rewritten); any drift
  documented.

## Risk budget

Low: code motion plus one test-helper hardening. Main risk is
import-path breakage — mitigated by `pub(crate) use` re-exports so no
test file's imports change. Escalation boundary: anything outside
`crates/camel-cli/src/commands/job/` (plus its test files) stops the
mission.

## References

- bd: `rc-w17ah` (p3, task)
- CONTEXT-MAP.md: camel-cli = control-plane entry; no domain-language
  changes (no renames).
