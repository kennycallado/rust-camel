# Tasks: route-stop-through-carry

Worktree: `/home/shared/rust-camel-worktrees/route-stop-through-carry`.
Every command runs from that directory with
`CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target`.

No production-code change is in scope: `run_steps` already implements the
contract. The deliverable is the contract lock (four tests) plus recorded
mutation evidence. Tests go at the **top level** of
`route_compiler_tests.rs` (not inside `mod cancellation_tests`) and are
`#[tokio::test]` async functions; that module already sees `run_steps`,
`SharedSnapshot`, `CompiledStep`, `DISPATCH_CANCEL`, `PipelineRuntimeCtx` and
`make_test_exchange` via `use super::*`.

## camel-core — pipeline test module

### Task 1.1: carry-aware short-circuit pair (tests 1 and 2) plus the doubles

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs` (modified)

**Steps:**
1. Add two top-level imports (one module per `use`, ADR-0091):
   `use std::sync::atomic::AtomicUsize;` — the file's top-level import is only
   `{AtomicBool, Ordering}`; the `AtomicUsize` import in the file lives inside a
   nested test module and is not in scope here — and
   `use tokio_util::sync::CancellationToken;`. Do **not** add a `RetryableStep`
   import — `step.invoke(...)` on a `&mut dyn RetryableStep` resolves through the
   trait already named in the type, and an unused import fails clippy.
2. Add `#[derive(Clone)] struct CarrySegment { entries: Arc<AtomicUsize>, cancel: CancellationToken, error: CamelError }`
   with `impl OutcomePipeline`: `clone_box` returns `Box::new(self.clone())`;
   `run` increments `entries` with `Ordering::SeqCst`; on the **first** entry it
   calls `self.cancel.cancel()` and returns `PipelineOutcome::Failed(error)`;
   on later entries it returns `PipelineOutcome::Completed(exchange)`. This
   shape mirrors the transacted segment: the dispatch token is cancelled while
   the step is in flight, so the pre-step check cannot fire.
3. Add `fn carry_segment_step(segment: CarrySegment) -> CompiledStep` returning
   `CompiledStep::Segment { segment: OutcomeSegment::new(Box::new(segment)), body_contract: None, lifecycle: None, label: Some("transacted".into()) }`.
4. Add `struct CountingHandler { match_policy_calls: Arc<AtomicUsize>, retry_step_calls: Arc<AtomicUsize>, handle_step_calls: Arc<AtomicUsize>, seen_errors: Arc<Mutex<Vec<CamelError>>> }`
   with `#[async_trait::async_trait] impl RouteErrorHandler for CountingHandler`:
   - `match_policy` increments `match_policy_calls`, pushes `error.clone()` into
     `seen_errors`, returns `Some(PolicyId(0))`;
   - `retry_step` increments `retry_step_calls`, then invokes `step` once with
     `original.branch_clone()`: `Completed(ex)` → `RetryOutcome::Recovered(ex)`,
     `Stopped(ex)` → `RetryOutcome::Stopped(ex)`, `Failed(e)` →
     `RetryOutcome::Exhausted { exchange: original, error: e, policy: Some(PolicyId(0)) }`;
   - `handle_step` increments `handle_step_calls`, returns `Ok(StepDisposition::Propagate(error))`;
   - `handle_boundary` returns `Ok(ex)`.
5. Add
   `async fn run_steps_under_dispatch(step: CompiledStep, handler: Arc<dyn RouteErrorHandler>, token: CancellationToken, trace: bool, ctx: &PipelineRuntimeCtx) -> PipelineOutcome`
   that builds `SharedSnapshot(Arc::from([step]))` and awaits
   `DISPATCH_CANCEL.scope(Some(token), async { run_steps(steps, make_test_exchange(), Some(handler), trace, "rt-carry", ctx).await })`.
6. Add test `post_invoke_carry_of_consumer_stopping_short_circuits`: build
   `CamelError::ConsumerStopping.with_cleanup(TransactionError::RollbackUncertain { datasource: "pg".into() }, TransactionOutcome::Detached)`,
   a `CarrySegment` carrying it (entry counter + fresh `CancellationToken`), a
   `CountingHandler`, and run with `trace = false` and
   `PipelineRuntimeCtx::compile_time()`.
7. Add test `post_invoke_bare_consumer_stopping_is_unchanged`: same shape with
   `CamelError::ConsumerStopping` and `trace = false`.

**Tests:** (executable spec — name, arrange, act, assert)
- `post_invoke_carry_of_consumer_stopping_short_circuits`:
  arrange = segment cancels the dispatch token mid-flight then returns
  `Failed(WithCleanup { primary: ConsumerStopping, cleanup: RollbackUncertain { datasource: "pg" }, outcome: Detached })`,
  handler counts calls; act = `run_steps_under_dispatch(..., trace=false)`; assert =
  outcome matches that carry with `primary` `ConsumerStopping`, `cleanup`
  `RollbackUncertain { datasource == "pg" }` and finalization `Detached`;
  segment entries `1`; `match_policy_calls == 0`; `retry_step_calls == 0`;
  `handle_step_calls == 0`; `seen_errors` empty. (Bind the pattern variables as
  `primary`, `cleanup`, `finalization` — do not shadow `outcome`.)
- `post_invoke_bare_consumer_stopping_is_unchanged`:
  arrange = segment cancels the token mid-flight then returns
  `Failed(ConsumerStopping)`; act = same; assert = outcome is exactly
  `PipelineOutcome::Failed(CamelError::ConsumerStopping)`; entries `1`; all
  three handler counters `0`; `seen_errors` empty.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- post_invoke_carry_of_consumer_stopping_short_circuits` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- post_invoke_bare_consumer_stopping_is_unchanged` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- The pre-existing `post_invoke_cancel_sees_the_primary_of_a_carry` still passes untouched.

- [x] 1.1

### Task 1.2: counter-cases — a non-stop carry retries, a carried stop emits nothing

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs` (modified)

**Steps:**
1. Add to the existing `LanguageMetricRecorder` (do not replace it) a method
   `fn counter_calls_named(&self, name: &str) -> Vec<String>` returning the
   recorded `record_counter` entries whose key starts with `"{name}:"` (the
   existing `counter_calls()` keeps filtering for the language counter).
2. Add test `post_invoke_carry_of_a_business_error_still_retries`: `CarrySegment`
   carrying `CamelError::ProcessorError("boom".into()).with_cleanup(TransactionError::RollbackUncertain { datasource: "pg".into() }, TransactionOutcome::Detached)`,
   `CountingHandler`, `trace = false`.
3. Add test `carried_stop_does_not_emit_retry_attempts`: `CarrySegment` carrying
   the same `ConsumerStopping` carry as test 1, `CountingHandler`, **`trace = true`**
   (the `TracedSegmentStep` branch), and a context built as
   `PipelineRuntimeCtx { metrics: recorder.clone(), route_id: "rt-carry".into() }`
   with `recorder = Arc::new(LanguageMetricRecorder::default())`.

**Tests:**
- `post_invoke_carry_of_a_business_error_still_retries`:
  arrange = the carry above; act = `run_steps_under_dispatch(..., trace=false)`;
  assert = `match_policy_calls == 1`, `retry_step_calls == 1`, segment entries
  `2`, outcome `PipelineOutcome::Completed(_)`, and `seen_errors[0]` is the
  **intact** carry (primary `ProcessorError("boom")`, cleanup
  `RollbackUncertain { datasource == "pg" }`, finalization `Detached`).
  (`Completed` is a `run_steps` contract under the double: the real handler's
  own dispatch hook would stop redelivery — `design.md` audit row 13.)
- `carried_stop_does_not_emit_retry_attempts`:
  arrange = carried stop, traced path, recording metrics; act = same;
  assert = outcome is the carry (`Failed(WithCleanup { .. })`), entries `1`,
  all three handler counters `0`, `seen_errors` empty, and
  `recorder.counter_calls_named("pipeline_disposition")` is empty.

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- post_invoke_carry_of_a_business_error_still_retries` exits 0.
- `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- carried_stop_does_not_emit_retry_attempts` exits 0.
- `cargo fmt --check --all` and `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0.
- The four prescribed test names exist exactly: `post_invoke_carry_of_consumer_stopping_short_circuits`, `post_invoke_bare_consumer_stopping_is_unchanged`, `post_invoke_carry_of_a_business_error_still_retries`, `carried_stop_does_not_emit_retry_attempts`.

- [x] 1.2

### Task 1.3: mutation evidence and full verification

**Files:**
- `/home/shared/tmp/route-stop-through-carry/mutation-evidence.md` (new, outside the repo)
- `crates/camel-core/src/lifecycle/adapters/route_compiler.rs` (temporarily edited, restored — never committed)

The evidence file lives **outside** the change directory: `xtask hash-artifacts`
hashes every file in `openspec/changes/route-stop-through-carry/` except
`.bless.json` and `.review.json`, so adding a file there would break the
blessed spec hash.

**Steps:**
1. Record the baseline:
   `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- route_compiler`
   exits 0 (whole pipeline module).
2. Mutation A (pre-fix shape): in `run_steps` replace
   `if dispatch_cancelled() && is_cancelled_failure(&outcome) {\n            return outcome;\n        }`
   with
   `if dispatch_cancelled() && matches!(&outcome, PipelineOutcome::Failed(CamelError::ConsumerStopping)) {\n            return PipelineOutcome::Failed(CamelError::ConsumerStopping);\n        }`.
3. Mutation B (over-broad): replace the body of `is_cancelled_failure` with
   `matches!(outcome, PipelineOutcome::Failed(e) if is_graceful_stop(e) || matches!(e, CamelError::WithCleanup { .. }))`
   — a strict superset of the real predicate. Do not use a plain
   `Failed(WithCleanup { .. })` match: that also stops matching a bare stop and
   fails test 2, which is not the mutation under test.
4. Mutation C (fresh error): keep the real predicate but replace `return outcome;`
   with `return PipelineOutcome::Failed(CamelError::ConsumerStopping);`.
5. After **each** mutation run these four commands separately and record the
   pass/fail line for each:
   - `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- post_invoke_carry_of_consumer_stopping_short_circuits`
   - `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- post_invoke_bare_consumer_stopping_is_unchanged`
   - `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- post_invoke_carry_of_a_business_error_still_retries`
   - `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib -- carried_stop_does_not_emit_retry_attempts`

   Restore after each mutation with
   `git checkout -- crates/camel-core/src/lifecycle/adapters/route_compiler.rs`.
6. Write `mutation-evidence.md` in `/home/shared/tmp/route-stop-through-carry/`
   with: the baseline command and result, a table of mutation → failing test
   names → passing test names, the raw `test result:` lines, and the restore
   command used.
7. Confirm `git diff --stat HEAD -- crates/camel-core/src/lifecycle/adapters/route_compiler.rs`
   prints nothing (no production diff), regardless of whether the test file is
   committed at that point.

**Tests:**
- Expected mutation A: `post_invoke_carry_of_consumer_stopping_short_circuits`
  and `carried_stop_does_not_emit_retry_attempts` FAIL; the other two PASS.
- Expected mutation B: only
  `post_invoke_carry_of_a_business_error_still_retries` FAILS; the other three
  PASS. (The pre-existing helper test
  `post_invoke_cancel_sees_the_primary_of_a_carry` would also fail under B; it is
  not in this run set and is not evidence either way.)
- Expected mutation C: `post_invoke_carry_of_consumer_stopping_short_circuits`
  and `carried_stop_does_not_emit_retry_attempts` FAIL; the other two PASS.
- A mutation that produces a different failure set is a finding: stop and report
  it, do not adjust the tests to match.

**Acceptance:**
- `/home/shared/tmp/route-stop-through-carry/mutation-evidence.md` exists and
  contains the three mutations with their failing/passing test names and raw
  `test result:` lines.
- `git diff --stat HEAD -- crates/camel-core/src/lifecycle/adapters/route_compiler.rs`
  is empty.
- `CARGO_TARGET_DIR=/home/shared/tmp/route-stop-through-carry/target cargo test -p camel-core --lib` exits 0 after the final restore.
- Nothing new exists under `openspec/changes/route-stop-through-carry/` except
  the files the previous tasks left (`git status --short openspec/changes/route-stop-through-carry`
  shows no `mutation-evidence.md`).

- [x] 1.3
