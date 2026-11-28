# Tasks: deprecated-seed-audit

Single phase. Worktree root: `/home/shared/rust-camel-worktrees/deprecated-seed-audit`
(all commands run there; the main checkout does not hold these edits). The
audit deletions were applied on the worktree during the
design probes (probe-then-delete per the blessed method); each task below
independently verifies the exact end state with the owning commands and is
dispatchable to a worker on its own. No new test modules — the evidence is
the recorded probe transcripts plus existing tests.

## camel-processor

### Task 1.1: Remove the dead suppression and skip from the error_handler re-export

**Files:**
- `crates/camel-processor/src/lib.rs` (modified)

**Steps:**
1. Confirm `crates/camel-processor/src/lib.rs` contains, above the
   multi-line `pub use error_handler::{` item (re-exporting
   `DefaultRouteErrorHandler`, `ErrorHandlerLayer`, `ErrorHandlerService`,
   `RouteErrorHandler`, `invoke_processor`), neither `#[rustfmt::skip]`, nor
   `#[allow(deprecated)]`, nor any `// allow-deprecated:` marker line —
   the item starts directly after the
   `pub use enrichment_strategy::{EnrichmentStrategy, ThrowOnNoPoll, UseEnrichedBody};`
   statement.
2. Run `cargo build -p camel-processor` with
   `CARGO_TARGET_DIR=/home/shared/tmp/deprecated-seed-audit/target`; read
   stderr and confirm zero `^warning` lines (deprecation would be a warning,
   not an error).
3. Run `cargo fmt -p camel-processor -- --check` and confirm exit 0 — proves
   the removed `#[rustfmt::skip]` was dead.
4. Run the crate's declared lane: `cargo test -p camel-processor` with
   `CARGO_TARGET_DIR=/home/shared/tmp/deprecated-seed-audit/target`; confirm
   exit 0.

**Tests:** (executable spec — no new tests; existing coverage)
- `tst006_error_handler_invoked_on_failure`: setup — `ErrorHandlerService`
  with a failing inner processor and a recording handler; action —
  `svc.oneshot(ex)` on a failing exchange; assert — result ok, exchange has
  error, handler invoked. Command:
  `cargo test -p camel-test -- tst006 tst007`; expected — pass (the
  re-export is the import path these tests use via `camel_processor`).
- Note: no NEW test is added — `ErrorHandlerService` and its siblings keep
  their public re-export unchanged; only attributes were deleted.

**Acceptance:**
- `grep -c "allow(deprecated)\|rustfmt::skip" crates/camel-processor/src/lib.rs` prints `0` (grep exits 1 at count 0 — expected; judge the printed count, not `$?`).
- `cargo build -p camel-processor` exits 0 with zero `^warning` lines in stderr.
- `cargo fmt -p camel-processor -- --check` exits 0.
- `cargo test -p camel-processor` exits 0 (the AGENTS.md declared lane for this crate).

- [x] 1.1

## camel-test

### Task 1.2: Remove the seeded suppressions from tst006 and tst007

**Files:**
- `crates/camel-test/src/harness.rs` (modified)

**Steps:**
1. Confirm both `#[tokio::test]` attributes for
   `tst006_error_handler_invoked_on_failure` and
   `tst007_dead_letter_channel_receives_failed_exchange` are directly
   followed by the `async fn` lines — no `#[allow(deprecated)]`, no
   `// allow-deprecated:` marker between them; test bodies unchanged.
2. Run `cargo test -p camel-test -- tst006 tst007` with
   `CARGO_TARGET_DIR=/home/shared/tmp/deprecated-seed-audit/target` and
   confirm `2 passed; 0 failed` on the `Running unittests src/lib.rs` line
   (the command runs many binaries; all others report `0 passed; 0 failed`).
3. Confirm the only `allow(deprecated)` left under `crates/` is
   `crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs`
   (`resources_subscribe_declines`) with its marker naming the rmcp
   `subscribe` method.

**Tests:** (executable spec — existing behavioural coverage, unchanged)
- `tst006_error_handler_invoked_on_failure`: setup — `ErrorHandlerService::new(failing, Some(handler), vec![(policy, None)])` with `ExceptionPolicy::new(|_| true)`; action — `svc.oneshot(ex)` where the inner processor fails with `CamelError::ProcessorError("boom")`; assert — result is ok, exchange `has_error()`, handler flag set. Command: `cargo test -p camel-test -- tst006 tst007`; expected — pass.
- `tst007_dead_letter_channel_receives_failed_exchange`: setup — `ErrorHandlerService::new(failing, Some(dlc), vec![])` with a capturing DLC processor; action — `svc.oneshot(ex)` on a failing exchange; assert — result ok, DLC received exactly one exchange, that exchange `has_error()`. Command: same; expected — pass.
- Note: no NEW tests. These two existing tests are the behavioural coverage the deleted suppressions sat on; the mission order rules new test modules out of scope.

**Acceptance:**
- `grep -rn "allow(deprecated)" crates/ | grep -v camel-component-mcp` prints nothing (pipeline exits 1 when empty — expected; judge the printed output, not `$?`).
- `cargo test -p camel-test -- tst006 tst007` shows `2 passed; 0 failed`.
- `cargo test -p camel-test --features integration-tests --no-run` exits 0.

- [x] 1.2

## xtask ratchet

### Task 1.3: Shrink the ratchet to 1 and keep the lint green

**Files:**
- `scripts/xtask/ratchet-allow-deprecated.max` (modified)

**Steps:**
1. Confirm the file's single data line is `1` and the inventory comment
   block lists only `resources_subscribe_declines` (camel-component-mcp)
   with the rc-rgajy audit date; the three audited entries are gone.
2. Run `cargo xtask lint-no-deprecated` with
   `CARGO_TARGET_DIR=/home/shared/tmp/deprecated-seed-audit/target`; confirm
   exit 0 and the output is `lint-no-deprecated: OK (no violations)` —
   success prints no count; exit 0 proves marked == ratchet (the count
   appears only on mismatch).
3. Run `cargo test -p xtask` with
   `CARGO_TARGET_DIR=/home/shared/tmp/deprecated-seed-audit/target` and
   confirm the suite passes, including the
   `lint_no_deprecated` ratchet tests (`ratchet_exceeded_fails_naming_ratchet_file`,
   `ratchet_stale_fails_naming_ratchet_file`, `ratchet_equal_passes`, and the ratchet-file
   error cases) and the `artifact_hash` tests
   (`hash_is_deterministic`, `checkbox_normalization`,
   `content_change_detected`).

**Tests:** (executable spec — existing xtask test suite)
- `artifact_hash::tests::checkbox_normalization`: setup — temp dir with a tasks.md holding `- [x] done`; action — hash, rewrite to `- [ ] done`, re-hash; assert — both hashes equal (checkbox normalization, keeps the plan-bless hash stable as tasks complete). Command: `cargo test -p xtask artifact_hash`; expected — pass.
- `lint_no_deprecated` ratchet tests: setup — fixture trees with marked suppressions and ratchet files above/below/equal; action — run the lint command over each fixture; assert — non-zero above, non-zero stale below, zero equal (the 4-value fixtures are unit fixtures, independent of the workspace's real count 1). Command: `cargo test -p xtask lint_no_deprecated`; expected — pass.
- Note: no NEW tests; `cargo test -p xtask` covers the ratchet-equality logic unchanged by this data-only edit.

**Acceptance:**
- `grep -v '^#' scripts/xtask/ratchet-allow-deprecated.max | tail -1` prints `1`.
- `cargo xtask lint-no-deprecated` exits 0 printing `lint-no-deprecated: OK (no violations)` with the ratchet file at `1` (exit 0 proves marked == ratchet).
- `cargo test -p xtask` exits 0 with all tests passing.

- [x] 1.3
