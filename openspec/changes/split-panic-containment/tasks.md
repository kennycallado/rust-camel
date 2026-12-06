# Tasks: split-panic-containment

Single-phase change (design.md has no `## Phases` section). One module, one
implementation task: the tests are the work; the fix mirrors
`multicast_segment.rs:178-249` (rc-f88o precedent). The MODIFIED multicast
requirement in the delta changes no multicast behavior (delegation text only);
its scenarios are exercised by the existing `multicast_segment_tests.rs`
suite, which runs as part of `cargo test -p camel-processor` (Task 1.1
acceptance).

## camel-processor

### Task 1.1: Contain panicking parallel split branches as representative Failed outcomes

**Files:**
- `crates/camel-processor/src/split_segment.rs` (modified)

**Steps:**
1. **RED first.** In the existing `#[cfg(test)] mod tests` of
   `split_segment.rs`, add a `PanickingBody` helper (Clone; `OutcomePipeline`
   impl; on `run`, inspects the fragment body text — for the configured
   panicking fragment(s): sets a shared `Arc<AtomicBool>` "ran" flag, then
   `panic!("boom")` with NO await between flag and panic; other fragments:
   optional barrier-wait, then `PipelineOutcome::Completed(exchange)` or a
   normal `Failed(CamelError::ProcessorError(...))` as the test needs). Write
   the four test functions exactly as specified in **Tests** below. Run
   `export CARGO_TARGET_DIR=/home/shared/tmp/split-panic-containment/target
   TMPDIR=/tmp; cargo test -p camel-processor --lib split` and capture the
   full output verbatim to
   `/home/shared/tmp/split-panic-containment/repro-before.txt`. EXPECTED RED
   STATE: `parallel_split_panicked_branch_is_failed_not_silent_drop` fails
   (observes `Completed`, the silent drop),
   `parallel_split_fail_fast_propagates_lowest_index_panic` fails (observes
   fragment 1's normal error instead of fragment 0's panic representative),
   `parallel_split_all_fragments_panicked_returns_representative_failed`
   fails (observes `Completed(original)`),
   `parallel_split_stopped_wins_over_panicked_branch` passes already
   (Stopped wins by CAS whether or not the panic is contained) — it is a
   regression guard, its non-vacuousness comes from the `frag1_ran` flag
   assertion.
2. Inside the body of `parallel_split` (fn-local, per ADR-0091
   locally-scoped trait imports — do NOT add a file-wide import), add
   `use futures::FutureExt;` and `use std::panic::AssertUnwindSafe;`.
3. In `parallel_split`'s spawned task closure, keep the pre-start gate and
   the semaphore-acquisition arm exactly as-is (they stay OUTSIDE the
   catch). Replace the tail of the closure — currently
   `let outcome = body.run(frag).await;` followed by the Stop-CAS
   `if let PipelineOutcome::Stopped(_)` block — with an inner `async` block
   containing BOTH the `body.run(frag).await` call AND the existing Stop-CAS
   logic verbatim (the CAS stays inside the caught future so a `Stopped`
   branch is observed before any unwind mapping, mirroring
   `multicast_segment.rs:178-206`). Await
   `AssertUnwindSafe(outcome).catch_unwind()`; on `Ok(o)` yield `o`; on
   `Err(panic_payload)` yield
   `PipelineOutcome::Failed(CamelError::ProcessorError(format!(
   "split branch {idx} panicked")))` and call `std::mem::forget(panic_payload)`
   BEFORE returning the failure (forget prevents a second panic from the
   payload's `Drop` outside `catch_unwind`, mirroring
   `multicast_segment.rs:239-247`). Add a regular `//` comment above the
   local catch carrying the same contract note as multicast's (bd
   rc-f88o/rc-u1cak.1: panicking branch is zero-success attempted work under
   ADR-0058, mapped to a representative `Failed(ProcessorError)`;
   mem::forget/no-second-panic discipline; panic payload Drop note). A `///`
   doc comment on a statement would trigger `unused_doc_comments` under
   `-D warnings` — use `//`. Do NOT touch the JoinSet drain loop's
   `if let Ok((idx, Some(o)))` shape, the Stopped precedence block, the
   failure-selection loops, aggregation, sequential_split, or any other
   file.
4. **GREEN.** Re-run
   `export CARGO_TARGET_DIR=/home/shared/tmp/split-panic-containment/target
   TMPDIR=/tmp; cargo test -p camel-processor` (the full crate lane — also
   proves the untouched multicast/recipient_list suites stay green). Capture
   the output verbatim to
   `/home/shared/tmp/split-panic-containment/repro-after.txt`.
5. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-processor --all-targets -- -D warnings` (with the
   same CARGO_TARGET_DIR/TMPDIR exports); fix any findings.

**Tests:** (executable spec — name, arrange, act, assert; all
`#[tokio::test(flavor = "multi_thread")]`, splitter = `SplitSource::Sync`
producing fragments with bodies `"frag-0"`, `"frag-1"`, ... as in the
existing tests at `split_segment.rs:549-661`; run with
`cargo test -p camel-processor --lib`)

- `parallel_split_panicked_branch_is_failed_not_silent_drop`: arrange 3
  fragments, `PanickingBody` panicking on `"frag-1"` only, fragments 0 and 2
  return `Completed`, `parallel: true`, `stop_on_exception: false` → run
  `camel_api::OutcomePipeline::run` → assert result is
  `PipelineOutcome::Failed(err)` with `err.to_string()` containing
  `"split branch 1 panicked"`; any `Completed(_)` outcome fails the test
  (this is the bd rc-u1cak.1 reproduction: before the fix the split returns
  `Completed` built from fragments 0 and 2).
- `parallel_split_all_fragments_panicked_returns_representative_failed`:
  arrange 2 fragments, `PanickingBody` panicking on BOTH (`"frag-0"` and
  `"frag-1"`), `stop_on_exception: false` → run → assert
  `PipelineOutcome::Failed(err)` with `err.to_string()` containing
  `"split branch 1 panicked"` (highest-index LastWins after the index sort),
  and NOT `Completed(_)` and NOT `Stopped(_)`.
- `parallel_split_stopped_wins_over_panicked_branch`: arrange 2 fragments;
  BOTH bodies await the same 2-party `tokio::sync::Barrier` immediately
  after passing their pre-start gates (rendezvous guarantees both are
  in-flight before either produces an outcome). Fragment 1 (`"frag-1"`)
  sets its `frag1_ran` flag and panics immediately after the barrier (no
  intervening await); fragment 0 (`"frag-0"`) returns
  `PipelineOutcome::Stopped(ex)` with body `"stopped-by-frag-0"` after the
  barrier; `stop_on_exception: false` → run wrapped in
  `tokio::time::timeout(Duration::from_secs(5), ...)` (a rendezvous failure
  must fail loudly, never hang CI) → assert result is
  `PipelineOutcome::Stopped(ex)` with
  `ex.input.body.as_text() == Some("stopped-by-frag-0")` (lowest-index
  intentional halt wins per ADR-0025 §3), NOT `Failed(_)`, NOT
  `Completed(_)`, AND `frag1_ran == true` (both fragments provably executed —
  the pre-start gate must not have skipped the panicker, making the test
  vacuous). EITHER task may resume first after the barrier — the panic may
  precede OR follow fragment 0's Stop-CAS record; the outcome is
  order-agnostic (the intentional halt always wins). Do NOT claim or encode
  a fixed ordering.
- `parallel_split_fail_fast_propagates_lowest_index_panic`: arrange 2
  fragments; fragment 0 (`"frag-0"`) panics, fragment 1 (`"frag-1"`) returns
  a NORMAL `Failed(CamelError::ProcessorError("normal failure-1"))` (two
  DISTINCT failures prove index selection); `stop_on_exception: true` → run
  → assert `PipelineOutcome::Failed(err)` with `err.to_string()` containing
  `"split branch 0 panicked"` (lowest failed index wins under fail-fast) and
  NOT containing `"normal failure-1"`.

**Acceptance:**
- `/home/shared/tmp/split-panic-containment/repro-before.txt` exists and
  shows the RED state (reproduction test observing `Completed` — the silent
  drop evidence), repro-after.txt shows all four tests green.
- `export CARGO_TARGET_DIR=/home/shared/tmp/split-panic-containment/target
  TMPDIR=/tmp; cargo test -p camel-processor` exits 0 (crate lane per
  AGENTS.md COMPONENT LANES; includes untouched multicast suites).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- Diff confined to `crates/camel-processor/src/split_segment.rs`; no new
  `unwrap()` outside tests; no change to the drain loop shape, Stopped
  precedence, semaphore arm, aggregation, or sequential_split.

- [x] 1.1
