# Design: jobflags-extract

## Approach

Pure relocation of the dynamic-flag engine from
`crates/camel-cli/src/commands/job/mod.rs` (2163 lines @ main `2f35d4fea`)
into a new sibling `crates/camel-cli/src/commands/job/flags.rs`, next to
`document.rs`. No behavior change, no renames, no signature changes beyond
visibility.

### Probe: exact item inventory (line numbers @ 2f35d4fea)

| item | mod.rs lines | callers (verified by grep: no other file references these names) |
|---|---|---|
| `tail_config_override` | doc 142–148, fn 149–175 | `run_job` :984; `tests.rs` :603 import, :753–771 calls |
| `tail_has_help` | doc 177–180, fn 181–185 | `run_job` :1000; `lower_dynamic_flags` :795 (internal, moves along); `tests.rs` :603 import, :768–771 calls |
| `tail_terminator_boundary` | doc 187–201, fn 202–219 | `run_job` :962; `flags_tests.rs` :9 |
| `LoweredDynamic` | doc 695–700, struct 701–705 | constructed only inside `lower_dynamic_flags`; fields `.pairs`/`.help`/`.report` read by `run_job` :1124/:1112/:1151 and `flags_tests.rs` :277–280 (all three, via inferred return type) |
| `DynamicFlagError` | doc 707–709, enum 710–722, `impl Display` 724–747 | `run_job` :973 (constructs `UnexpectedPositional`), :1100 (matches `Clap`), :1103; `flags_tests.rs` :9 |
| `lower_dynamic_flags` | doc 749–775, fn 776–944 | `run_job` :1098; `flags_tests.rs` :9 |

Verified: no `impl Error for DynamicFlagError` exists (Display only);
`#[derive(Debug)]` only. Moved code's external deps: `document::JobArgType`
and `document::JobArgumentDeclarations` (both `pub(crate)` in document.rs
:130/:176), `JobArgs::augment_args` (`pub struct`, mod.rs :96,
`derive(Args)` — the trait method call needs `clap::Args` in scope, imported
at mod.rs :64), bare `PathBuf` (mod.rs top-level `use std::path::{Path,
PathBuf}`), `std::ffi`/`std::fmt` written inline-qualified, and clap items
imported inside the function body (travel with the code). Callers outside
`run_job`: `flags_tests.rs` :9 (`use super::{DynamicFlagError,
lower_dynamic_flags, tail_terminator_boundary};` + :8 `use
super::document::{self, JobArgType, JobDocError};`) and `tests.rs` :603
(`use super::{tail_config_override, tail_has_help};`, calls :753–771).
A crate-wide grep for all six names confirms no other file references them
(help.rs, signal.rs, batch.rs, run.rs are clean).

### Move mechanics

`flags.rs` = module doc + four new imports (`use std::path::PathBuf; use
super::document; use super::JobArgs; use clap::Args;`) + the two moved
blocks byte-identical (prescan block 142–219, engine block 695–944, blanks
preserved). `use clap::Args;` is required for the trait method
`JobArgs::augment_args(...)`; `run_job` keeps its own import (it calls
`augment_args` at :1045), so the parent import is untouched. The other
imports keep bare `document::` / `JobArgs` / `PathBuf` references
untouched, so the moved bodies do not change by one token. `mod.rs` =
delete those two blocks, add two declarations: `mod flags;` (alphabetical:
after `mod document;`) and one private `use
flags::{DynamicFlagError, lower_dynamic_flags, tail_config_override,
tail_has_help, tail_terminator_boundary};`.

### Visibility decision (minimum sufficient)

`pub(super)` on: the three `tail_*` fns, `LoweredDynamic` (+ its three
fields, read by `run_job`), `DynamicFlagError`, `lower_dynamic_flags`.
Enum variants inherit enum visibility; the `Display` impl needs none.
`pub(super)` on items in `flags` is visible throughout the `job` subtree —
exactly the reach `run_job` (parent), `tests.rs`, and `flags_tests`
(descendants of `job`) need; nothing outside `job` gains access. No
`pub(crate)` or wider.

### flags_tests + tests wiring decision (mission deliverable 1)

**Chosen: keep both test modules declared in `mod.rs` unchanged**
(`#[cfg(test)] mod flags_tests;` at :56, `#[cfg(test)] mod tests;` at :47)
and expose the engine names to the parent via the private `use flags::{...}`
import. Private `use` bindings in `job` are visible to
its descendants (the same mechanism that already lets `flags_tests.rs` do
`use super::document::...` against the private `mod document;` binding), so
`use super::{DynamicFlagError, lower_dynamic_flags,
tail_terminator_boundary};` at flags_tests.rs :9 still resolves —
**flags_tests.rs stays byte-identical**, and every `run_job` call site stays
byte-identical too (bare names via the import). The same reasoning covers
`tests.rs` :603 (`use super::{tail_config_override, tail_has_help};`), and
`flags_tests.rs` :277–280's field reads of `LoweredDynamic` need no import
at all (inferred return type).
Rejected alternative: the mission's example wiring (`#[cfg(test)] #[path =
"flags_tests.rs"] mod flags_tests;` declared from `flags.rs`, matching the
`#[path]` style of run.rs :978 / test/runner.rs :1150) would also keep
flags_tests.rs byte-identical — flags.rs's own `use super::document;`
binding is visible to its test child, so `use super::document::...` at :8
would still resolve — but it relocates an existing declaration (mod.rs :56)
and adds a `#[path]` attribute for zero functional gain. The chosen wiring
preserves the existing test-module declaration site and needs no new
attributes; `#[path]` style stays reserved for test modules declared from
non-`mod.rs` files, as the crate does today.

### Byte-identical evidence (mission deliverable 3)

`git diff` alone is not the audit instrument: it omits the untracked
flags.rs. The audit is an extraction diff — pull the baseline blocks from
`git show 2f35d4fea:crates/camel-cli/src/commands/job/mod.rs` (ranges
142–219 and 695–944) and diff each against the corresponding flags.rs
block, allowing ONLY the prescribed `pub(super) ` token insertions inside
the blocks; every other byte must match. For `mod.rs` itself: the baseline
ranges are deleted in full, each seam (after the `}` at :140/:693, before
the doc comment at :221/:946) starts with the one leftover blank line from
the deleted block — i.e. exactly ONE adjacent blank-line deletion per seam
is permitted, because rustfmt collapses the resulting double blank (two
seams, reproduced under `cargo fmt`); beyond that, the only permitted
changes are the two added declarations (`mod flags;` and the
`use flags::{...}` import — counted as declarations, not physical lines;
rustfmt may wrap the use). Evidence is returned in the implementing task's
report; the conductor records it in the bd issue and the park report —
never by appending to design.md (apply-gate hash protection).

### skip_specs reason

No canon spec under `openspec/specs/` describes camel-cli internal module
layout; the change is relocation + visibility, zero behavior. `skip_specs:
true` set in the change `.openspec.yaml`. Docs: none reference the moved
functions' module path (grep over docs/ and crate docs found none); the
`//!` module doc on flags.rs is new text, not a moved doc.

### Verification baseline (pre-move, recorded by the conductor)

Environment note: the `binary_*` job tests probe a prebuilt `camel`
binary (`$CARGO_TARGET_DIR/debug/camel`); `cargo test --lib` does not
build the bin target (tests.rs :37 fails "camel binary not built" without
it). Run `cargo build -p camel-cli` first — no code change involved.

Pre-move filtered run (worktree @ 2f35d4fea + openspec artifacts only,
`cargo build -p camel-cli` then `cargo test -p camel-cli --lib
commands::job`, mission target dir): **176 passed; 0 failed; 0 ignored;
575 filtered out.** Post-move runs must reproduce these totals.

## Affected crates

- camel-cli: only `src/commands/job/{mod.rs, flags.rs (new)}`.

## Architecture boundaries

CLI surface only. No Runtime, DSL, Components, Services, Languages, or
Functions boundary is touched; no public (crate-external) API changes —
`pub(super)` is the widest new visibility and stops at the `job` module.

## Alternatives considered

- `#[path]` wiring from flags.rs (above): functionally equivalent —
  flags_tests.rs would also stay byte-identical — but relocates the
  existing `mod flags_tests;` declaration and adds a `#[path]` attribute
  for zero gain; rejected in favor of zero module-plumbing churn.
- `pub(super) use` re-exports in mod.rs instead of the private `use`:
  equivalent for tests but creates a second name surface; private `use` is
  strictly smaller.
- Qualified `flags::` call sites in `run_job` (six edits): rejected —
  gratuitous diff noise in untouched caller code; the private import keeps
  the "relocation + visibility only" diff contract literal.
