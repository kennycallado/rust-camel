# Tasks: jobflags-extract

Single-phase change (no `## Phase N` grouping; design.md has no `## Phases`
section). Module: camel-cli / `src/commands/job/`.

## camel-cli (src/commands/job)

### Task 1.1: Move the dynamic-flag engine from job/mod.rs to new flags.rs

**Files:**
- `crates/camel-cli/src/commands/job/flags.rs` (new)
- `crates/camel-cli/src/commands/job/mod.rs` (modified)

**Steps:**
1. Create `crates/camel-cli/src/commands/job/flags.rs` with a `//!` module
   doc (3–5 lines: dynamic-flag engine for the `camel job` command — tail
   pre-scans and phase-2 lowering of the raw tail against the document's
   declared `args:` block; moved verbatim from `job/mod.rs`, bd rc-gne15,
   pure relocation). Then exactly four imports, before the moved code:
   `use std::path::PathBuf;`, `use clap::Args;`, `use super::document;`,
   `use super::JobArgs;`.
2. Copy mod.rs baseline lines 142–219 from the base commit
   (`git show 2f35d4fea:crates/camel-cli/src/commands/job/mod.rs`) into
   flags.rs after the imports — that range is the doc comments + bodies of
   `tail_config_override`, `tail_has_help`, `tail_terminator_boundary`,
   blank lines preserved as in the baseline. Change ONLY the three `fn`
   keywords to `pub(super) fn`; every other byte identical.
3. Copy mod.rs baseline lines 695–944 (doc comments + `struct
   LoweredDynamic`, `enum DynamicFlagError`, `impl std::fmt::Display for
   DynamicFlagError`, `fn lower_dynamic_flags`) into flags.rs. Change ONLY:
   `struct LoweredDynamic` → `pub(super) struct LoweredDynamic`; its three
   fields → `pub(super) pairs`, `pub(super) help`, `pub(super) report`;
   `enum DynamicFlagError` → `pub(super) enum DynamicFlagError`; `fn
   lower_dynamic_flags` → `pub(super) fn lower_dynamic_flags`. The Display
   impl and all bodies stay byte-identical. Total across both blocks:
   exactly nine `pub(super) ` insertions.
4. In mod.rs delete exactly baseline lines 142–219 and 695–944.
5. In mod.rs add two declarations: `mod flags;` immediately after `mod
   document;` (:33, alphabetical within the module group), and `use
   flags::{DynamicFlagError, lower_dynamic_flags, tail_config_override,
   tail_has_help, tail_terminator_boundary};` inside the sibling-module
   import group: insert directly after the `pub(crate) use
   document::validate_job_declarations_for_compile;` line (:72), keeping
   the group sorted (document, flags, signal) — rustfmt's final placement
   governs. Do not touch any other line; rustfmt adjusts blank lines at
   the seams.
6. Run `cargo fmt` (collapses the one double-blank seam at :140/:221 and
   :693/:946), then `cargo fmt --check --all` must exit 0.
7. Run `cargo clippy -p camel-cli --all-targets -- -D warnings` — must exit
   0 with no new warnings.
8. Run `CARGO_TARGET_DIR=/home/shared/tmp/jobflags-extract/target
   TMPDIR=/home/shared/tmp cargo build -p camel-cli` FIRST (the `binary_*`
   job tests probe a prebuilt `$CARGO_TARGET_DIR/debug/camel`; `cargo test
   --lib` does not build the bin target — tests.rs :37 fails with "camel
   binary not built" otherwise), then
   `cargo test -p camel-cli --lib commands::job` — must exit 0.

Environment for every cargo command in this task:
`CARGO_TARGET_DIR=/home/shared/tmp/jobflags-extract/target
TMPDIR=/home/shared/tmp` (repo requires this; do not build into the main
checkout's target).

**Tests:** (pre-existing suites only; the move adds, removes, and edits NO
test. Baseline = the pre-move run recorded in design.md
§Verification baseline. `expected` for every row: green BEFORE the move
(baseline evidence) and green AFTER, with an identical test count.)
- `flags_tests::*` (whole module; includes `lower_empty_tail_is_identity`
  at flags_tests.rs :276–280 which reads all three `LoweredDynamic` fields
  through the inferred return type): setup = worktree at task start →
  action = `cargo test -p camel-cli --lib commands::job` → assert = every
  `flags_tests` test passes; total passed count equals the baseline count
  in design.md §Verification baseline (461-line test file unchanged, `git
  status` must show it untouched).
- `tests::tail_config_override_last_wins` and
  `tests::tail_has_help_exact_token` (tests.rs :753–771; these resolve the
  pre-scans via `use super::{tail_config_override, tail_has_help};` at
  tests.rs :603): same command → assert = both pass unchanged.
- Full `commands::job` filter (parse, help, signal, batch, document,
  startup-retry suites): same command → assert = zero failures and zero
  added/removed tests vs baseline.

**Acceptance:**
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo test -p camel-cli --lib commands::job` exits 0 and its `test
  result` line matches the baseline totals in design.md
  §Verification baseline.
- `git status --short` under `crates/camel-cli/` lists exactly
  `src/commands/job/flags.rs` (new) and `src/commands/job/mod.rs`
  (modified); `flags_tests.rs`, `tests.rs`, `document.rs`, `help.rs`,
  `signal.rs`, `batch.rs` are untouched.

- [x] 1.1

### Task 1.2: Byte-identical audit + camel-cli lane-row evidence

**Files:**
- none (evidence-producing task; no repo file is modified — the blessed
  change-dir hash must stay valid through apply/archive, so design.md is
  NOT edited post-bless; evidence is returned in this task's report and
  recorded by the conductor in the bd issue and the park report)

**Steps:**
1. Whole-file byte comparison of flags.rs (covers the ENTIRE file):
   a. Header: `grep -n '^use ' flags.rs` must list EXACTLY four use
      statements — `std::path::PathBuf`, `clap::Args`, `super::document`,
      `super::JobArgs` — as a set (rustfmt may sort them). Read the line
      number of block A's first line (`pub(super) fn
      tail_config_override` doc start); call it H. Then validate the
      ENTIRE prefix before H —
      `sed -n "1,$((H-1))p" flags.rs | grep -vcE '^(//!.*|use
      (std::path::PathBuf;|clap::Args;|super::document;|super::JobArgs;)|$)'`
      must report 0 — i.e. the prefix contains ONLY `//!` doc-comment
      lines, blank lines, and those four exact use lines; no attributes,
      comments, or code of any other shape (an injected `#[inline(never)]`
      or stray item must fail here).
   b. Reconstruct the expected body after the header:
      `{ git show 2f35d4fea:crates/camel-cli/src/commands/job/mod.rs |
      sed -n '142,219p'; echo; git show
      2f35d4fea:crates/camel-cli/src/commands/job/mod.rs | sed -n
      '695,944p'; } | sed -E -e
      's/^fn (tail_config_override|tail_has_help|tail_terminator_boundary|lower_dynamic_flags)\(/pub(super) fn \1(/'
      -e 's/^struct LoweredDynamic/pub(super) struct LoweredDynamic/'
      -e 's/^enum DynamicFlagError/pub(super) enum DynamicFlagError/' -e
      's/^    (pairs|help|report): /    pub(super) \1: /' >
      /tmp/expected_body.rs` — i.e. the two pinned baseline slices in
      order with one blank separator, carrying exactly the nine
      prescribed `pub(super) ` insertions.
   c. `tail -n +$((H)) flags.rs > /tmp/actual_body.rs && diff
      /tmp/expected_body.rs /tmp/actual_body.rs` — the diff must be
      EMPTY (EOF directly after block B's final `}` line). Any output is
      a defect: report and stop.
2. Extraction diff, block A (prescans): first read the actual first/last
   line numbers of block A inside flags.rs (the moved prescan block starts
   right after the four imports; the module doc sits at the top). Then run
   `diff <(git show 2f35d4fea:crates/camel-cli/src/commands/job/mod.rs |
   sed -n '142,219p') <(sed -n 'FIRST,LASTp'
   crates/camel-cli/src/commands/job/flags.rs)` substituting those two
   numbers for FIRST and LAST. The diff must contain only hunks whose
   entire delta is the `pub(super) ` token (each affected fn line appears
   as a paired removal/addition — that pairing is the expected shape; any
   other hunk content is a defect).
3. Extraction diff, block B (engine): same pattern with baseline range
   `695,944` and block B's actual flags.rs line numbers (the engine block
   follows block A after one blank line; EOF must follow block B's final
   `}`). The diff must contain only hunks whose entire delta is the
   `pub(super) ` token — the six expected pairs are struct + 3 fields +
   enum + fn; any other hunk content is a defect.
4. mod.rs audit: `git diff 2f35d4fea -- crates/camel-cli/src/commands/job/
   mod.rs` — the only permitted hunks are: the two block deletions
   (baseline 142–219, 695–944), at most one blank-line deletion at each
   seam (:140/:221 region and :693/:946 region — rustfmt's collapse of the
   double blank, per the blessed design.md audit section), and the two
   added declarations (`mod flags;`, `use flags::{...}`). Anything else is
   a defect: report and stop.
5. Emit the evidence block in the task report (for the conductor to
   record verbatim in bd + the park report): the header-prefix count from
   step 1a (must be 0), the whole-file byte-diff result (step 1c), the
   flags.rs block ranges used in steps 2–3, the four
   diff summaries, and the pre/post-move test-count lines from
   `cargo test -p camel-cli --lib commands::job` (pre-move baseline:
   176 passed; 0 failed; 575 filtered — design.md §Verification baseline).
6. Run the camel-cli lane row:
   `CARGO_TARGET_DIR=/home/shared/tmp/jobflags-extract/target
   TMPDIR=/home/shared/tmp cargo build -p camel-cli` (binary probe
   precondition, see tasks.md Task 1.1 step 8), then
   `CARGO_TARGET_DIR=/home/shared/tmp/jobflags-extract/target
   TMPDIR=/home/shared/tmp cargo test -p camel-cli --no-default-features
   --features flavor-regular,exec --no-fail-fast` — must exit 0 (disk
   floor: verify `df -BG /home/shared` shows ≥ 15G before starting).
7. Run `openspec validate jobflags-extract --type change --json` — must
   report valid.

**Tests:**
- lane-row suite (`cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --no-fail-fast`): setup = task 1.1 complete and
  reviewed → action = run the command with the mission target dir → assert
  = exit 0, no failing test in any suite.

**Acceptance:**
- Step 1a's header-prefix reject count is 0 (prefix = only `//!` doc
  lines, blanks, the four exact use lines) and step 1c's whole-file byte
  diff is EMPTY (expected-body reconstruction matches flags.rs
  byte-for-byte after the header).
- Both extraction diffs show only the nine `pub(super) ` token pairs and
  nothing else; EOF follows block B's final `}`.
- The mod.rs diff shows only the two block deletions, the two seam blank
  collapses, and the two declarations.
- Lane row exits 0; `openspec validate jobflags-extract --type change
  --json` reports valid.
- The evidence block (step 5) is present in the task report with concrete
  numbers; the conductor commits it into the bd issue and the park report.

- [x] 1.2

## Gates ownership (explicit assignment)

- Worker (tasks 1.1/1.2): `cargo fmt --check --all`, `cargo clippy -p
  camel-cli --all-targets -- -D warnings`, `cargo test -p camel-cli --lib
  commands::job` (after `cargo build -p camel-cli`), the camel-cli lane
  row, and `openspec validate jobflags-extract --type change --json`.
- Conductor (STAGE 4, before parking): `bash scripts/gates-local.sh` run
  in the worktree with `CARGO_TARGET_DIR=/home/shared/tmp/jobflags-extract/
  target TMPDIR=/home/shared/tmp` as a transient unit polled in-turn
  (never detached across turns), exit 0 required; conductor deviations per
  AGENTS.md (build + `--lib`/hexagonal additions; lint-commits skipped;
  N/A gates enumerated in the park report). This discharges the
  proposal.md acceptance criterion naming the sweep.
