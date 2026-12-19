# Tasks: camel-test-failure-expect-extract

## camel-cli

### Task 1.1: Extract the expectFailure block into `expect_failure.rs` (pure move)

**Files:**
- `crates/camel-cli/src/commands/test/expect_failure.rs` (new)
- `crates/camel-cli/src/commands/test/runner.rs` (modified)

**Steps:**
0. BASELINE (before touching any source): from the worktree run
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-failure-expect-extract/target
   cargo test -p camel-cli --lib 2>&1 | tee /tmp/baseline-lib.log`, then
   read Cargo's OWN exit status from `${PIPESTATUS[0]}` (never infer it
   from `tee`). The run must COMPILE and COMPLETE — a broken baseline run
   blocks the move. Record: (a) the exact `commands::test` pass set,
   (b) the ENTIRE failure inventory across every module (count + test
   names + failure class). Expected: `commands::job` failures only, all of
   the "camel binary not built" environmental class; any other failure in
   the baseline stops the task and is investigated before proceeding.
1. Create `crates/camel-cli/src/commands/test/expect_failure.rs` with the
   exact module header
   `//! Failure-expectation evaluation for \`expectFailure\` documents: the`
   / `//! harness-fault denylist and the \`<failure>\` row builder.`
   (two lines, no more), imports
   `use camel_api::{Body, CamelError};`, `use super::EndpointResult;`,
   `use crate::commands::test::document::ExpectFailureDoc;`, then the two
   moved items COPIED BYTE-IDENTICAL from `runner.rs` (doc comments included),
   each marked `pub(super)`:
   - `is_harness_fault(err: &CamelError) -> bool` (from `runner.rs:77-103`:
     doc comment lines 77-90 + fn lines 91-103, denylist of
     `EndpointCreationFailed`, `EndpointCreationFailedWithSource`,
     `ComponentNotFound`, `InvalidUri`, `Config`, `ConfigValidation`,
     `ConsumerStopping`, `ChannelClosed` via `err.primary()`).
   - `evaluate_failure_expectation(expect: &ExpectFailureDoc, error_text:
     &str) -> EndpointResult` (from `runner.rs:523-551`: doc comment lines
     523-526 + fn lines 527-551, `<failure>` row with PASS detail
     `matched expected failure: {error_text}` or FAIL
     `expected failure mismatch: expected {expected}, actual {error_text}`).
2. In `runner.rs`: delete the two moved blocks (lines 77-103 and 523-551,
   including their doc comments).
3. In `runner.rs`: remove `ExpectFailureDoc` from the
   `use super::document::{...}` import list at line 30 (keep the other
   seven names).
4. In `runner.rs`: insert at the bottom, BEFORE the existing
   `#[cfg(test)]` + `#[path = "runner_tests.rs"] mod runner_tests;`
   (lines 1088-1090, left intact):
   `#[path = "expect_failure.rs"] mod expect_failure;` followed by
   `use expect_failure::{evaluate_failure_expectation, is_harness_fault};`
   (plain private bindings — visible to the descendant `runner_tests`
   module, so its `use super::*` glob and its `is_harness_fault` call sites
   at lines 355, 375-382 stay byte-identical; the `DeliveryError` doc link
   `[is_harness_fault]` at line 68 keeps resolving).
5. Verify zero other diffs: `run_phases` call sites (lines 918, 920), the
   inline `<failure>` clean-delivery row (lines 934-945), `DeliveryError`
   (lines 66-75), and every error string/row label unchanged; no logic,
   test-semantics, or `document.rs` sibling edits. Byte-identity check:
   `git show 9a61907ec:crates/camel-cli/src/commands/test/runner.rs` and
   diff the retained blocks and the two moved blocks (bodies + doc
   comments) — the ONLY permitted textual delta on moved/retained lines is
   rustfmt wrapping the widened `pub(super)` signatures to fit the line
   width.

**Tests:** (executable spec — all PRE-EXISTING suite tests, none new)
- `eligible_route_failure_predicate` (runner_tests.rs:336, `#[test]`):
  arrange route/class-harness `CamelError`s (incl. `WithCleanup` carries) →
  act by calling `is_harness_fault` → assert each classified fault matches
  (line 375 `assert!(is_harness_fault(err), ...)`, line 355
  `!is_harness_fault(err)` for eligible route failures, lines 379-382
  WithCleanup carry-through). Must pass UNCHANGED via the `use super::*`
  path after the move.
- `expect_failure_matching_route_passes` (runner_tests.rs:388): route fails
  with eligible error, doc declares matching `expectFailure` message →
  delivery returns `<failure>` row PASS → assert outcome Ok with detail
  carrying the matched error text.
- `expect_failure_mismatch_fails` (runner_tests.rs:408): mismatching
  `message` matcher → assert `<failure>` row Err naming expected and actual.
- `expect_failure_route_succeeds_fails` (runner_tests.rs:429): clean
  delivery with `expectFailure` declared → assert `<failure>` row Err
  `expected the route to fail, but delivery succeeded`, no `<settle>` row.
- `expect_failure_ineligible_stays_doc_error` (runner_tests.rs:458):
  harness-fault failure (endpoint creation) with `expectFailure` → assert
  doc_error path, not a `<failure>` row.
- `expect_failure_stops_at_first_match` (runner_tests.rs:487): first input
  fails with matching error → assert delivery stops, later inputs not run.
- `expect_failure_no_settle_row_on_clean_delivery` (runner_tests.rs:540) and
  `expect_failure_no_settle_while_claim_held` (runner_tests.rs:563):
  clean delivery with `expectFailure` → assert a single `<failure>` row
  (verdict decided at delivery time; the pre-existing tests assert the row
  shape, not that settle code did not run — leave the tests unchanged).
- `route_failure_without_expect_failure_stays_doc_error`
  (runner_tests.rs:597): route fails with no `expectFailure` declared →
  assert doc_error path unchanged.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/camel-test-failure-expect-extract/target
  cargo test -p camel-cli --lib 2>&1 | tee /tmp/postmove-lib.log` from the
  worktree — keep the FULL log AND read Cargo's own exit status from
  `${PIPESTATUS[0]}`; the run must compile and complete. Three-part check:
  (a) HARD GATE: `cargo test -p camel-cli --lib commands::test` exits 0 —
  zero failures in `commands::test`; (b) PASS-SET EQUALITY: the set of
  passing `commands::test` test names parsed from the post-move log is
  EXACTLY equal to the step-0 baseline set (same names, same count — a
  test disappearing or turning ignored fails here); (c) WHOLE-INVENTORY
  COMPARISON: every failure in the post-move log must match the step-0
  baseline inventory exactly (same modules, same count, same names, same
  "camel binary not built" environmental class) — a NEW failure in ANY
  module fails this task. The `commands::job` missing-binary failures are
  pre-existing on main; record them explicitly as unrelated.

**Acceptance:**
- `cargo test -p camel-cli --lib commands::test` (with the mission
  `CARGO_TARGET_DIR`) exits 0 — zero failures in `commands::test`; the
  post-move `commands::test` pass-NAME set is EXACTLY equal to the
  step-0 baseline set; the post-move whole-log failure inventory is
  IDENTICAL to the step-0 baseline (same modules/count/names; no failure
  outside the pre-existing `commands::job` missing-binary class).
- `git -C /home/shared/rust-camel-worktrees/camel-test-failure-expect-extract status --short`
  shows exactly: ` M crates/camel-cli/src/commands/test/runner.rs` and
  `?? crates/camel-cli/src/commands/test/expect_failure.rs` (tracked AND
  untracked paths checked; `.bless.json` at the worktree root is expected
  mission bookkeeping).
- Moved fn bodies + doc comments byte-identical to base `9a61907ec`
  (compare against
  `git show 9a61907ec:crates/camel-cli/src/commands/test/runner.rs`; the
  only permitted textual delta on moved/retained lines is rustfmt wrapping
  the widened `pub(super)` signatures).
- `cargo fmt --check --all` exits 0 (mission target dir).
- `cargo clippy -p camel-cli -- -D warnings` exits 0, and
  `cargo clippy -p camel-cli --no-default-features --features
  flavor-regular,exec --all-targets -- -D warnings` exits 0 (the AGENTS.md
  registry's two exact camel-cli clippy rows, byte-identical to CI; do NOT
  invent a third permutation like default-features `--all-targets`).
- `cargo xtask lint-unwrap` exits 0.

- [x] 1.1

### Task 1.2: Full gate sweep + park evidence

**Files:**
- none (verification only; no repo file changes expected)

**Steps:**
1. Record `wc -l` for `runner.rs` and `expect_failure.rs` (before: 1090 /
   —; after: ≈ 1039 / ≈ 70).
2. Run `bash scripts/gates-local.sh` as a transient systemd unit that
   WAITS for the result in-turn (never detach-and-end-the-turn). Use a
   UNIQUE unit name per attempt so journal reads can never surface a
   stale row from a previous sweep:
   `UNIT="gates-camel-test-failure-expect-extract-$(cat
   /proc/sys/kernel/random/uuid)"`. Run with a CLEAN gate-selector
   environment: `GATES_ONLY` and `GATES_SKIP` UNSET (`env -u GATES_ONLY
   -u GATES_SKIP` if needed) — a non-default skip set or a `GATES_ONLY`
   narrowing must not be chosen by the worker. From the worktree, with
   the mission target dir passed through:
   `systemd-run --user --unit="$UNIT"
   --wait --collect
   --working-directory=/home/shared/rust-camel-worktrees/camel-test-failure-expect-extract
   --setenv=CARGO_TARGET_DIR=/home/shared/tmp/camel-test-failure-expect-extract/target
   nix develop -c bash scripts/gates-local.sh`
   `--wait` streams the unit's exit status to this shell, so the exit code
   is captured here in the same turn; capture ONLY this unit's journal via
   `journalctl --user -u "$UNIT"` for the per-gate report. Requires
   `df -h /home/shared` >= 55 G first. The script does NOT retain
   individual gate exit codes (`scripts/gates-local.sh:414-421,820-828`):
   build the per-gate PASS/FAIL/SKIP table from the emitted `PASS`/`FAIL`
   rows plus the summary's skip list — one row per registry gate. The
   sweep must NOT be PARTIAL (no `GATES_ONLY` divider line). The default
   skip set is exactly `lint-commits doc-guide-test cargo-audit audit
   lint-bridge-releases` (scripts/gates-local.sh:54) — any OTHER
   suppressed gate in the summary fails this task. The camel-cli lane
   PASS must be confirmed from THIS unit's journal by requiring the
   exact row `PASS lane camel-cli :: cargo test -p camel-cli
   --no-default-features --features flavor-regular,exec --no-fail-fast`
   (scripts/gates-local.sh:822) — a count-only, stale-journal, or
   differently-named camel-cli PASS is a park blocker.
3. Run `openspec validate camel-test-failure-expect-extract --type change
   --json` from the worktree.

**Tests:**
- `gates-local.sh` full registry sweep: unit exit 0 expected (network
  gates `lint-commits`/`doc-guide-test`/`cargo-audit` skipped by default;
  the camel-cli lane row
  `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --no-fail-fast` must appear as PASS, not skipped).
- `openspec validate ... --json`: `"passed": 1` with `skip_specs: true`.

**Acceptance:**
- Transient unit exit status 0 (captured via `--wait` in this turn), or
  named pre-existing failures with bd follow-up + main-branch
  verification, none expected here.
- Per-gate PASS/FAIL/SKIP table built from THIS attempt's journal rows +
  summary skips (complete, non-PARTIAL sweep); the only suppressed gates
  are the five documented defaults (`lint-commits`, `doc-guide-test`,
  `cargo-audit`, `audit`, `lint-bridge-releases`); the exact journal row
  `PASS lane camel-cli :: cargo test -p camel-cli --no-default-features
  --features flavor-regular,exec --no-fail-fast` present.
- `openspec validate` passes.

- [x] 1.2
