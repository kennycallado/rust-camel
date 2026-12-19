# Proposal: master-lease-step-down

## Why

After rc-77wln, four `reconcile_event` error exits still bypass the leadership task's graceful tail, so the lease `step_down` never runs when they fire: the initial-snapshot dispatch (`supervision.rs:129-133`), the watch-event dispatch (`:168-172`), the stale-stamp re-dispatch (`:219-228`), and the acquisition re-dispatch (`:327-336`). A leadership task that ends through any of these exits dies holding the lease until an external timeout reaps it. Additionally, `reconcile_event`'s own teardowns (the term-bump re-acquisition drain and the leadership-loss teardown) surface delegate task errors with no classification, and the term-bump acquisition-budget reset sits after the drain although canon says the reset is unconditional — with an exhausted old-epoch budget a drain error strands the consumer: the next tick refuses with no error recorded and the consumer stops silently. The shutdown-classification test in the harness passes vacuously because `SuccessDelegateConsumer::start` consumes any fault with its first `take()`, dropping `ErrorOnCancel` before the cancellation branch can see it.

This change implements bd `rc-46pat` (p3 bug), seeded by the mission 758 audit and the e_opus ruling of 2026-12-19, which authorized one fresh mission, no split.

## What Changes

- Route all four `reconcile_event` error exits through the existing rc-77wln fatal/graceful-tail pattern so the delegate teardown and the bounded `step_down` always run.
- Move the term-bump acquisition-budget reset before the drain in `reconcile_event`; the consult stays after the drain (no-zombie ordering).
- On a transient stale-stamp re-dispatch failure: drain → cancellation check (cancellation wins: no consult, no create, no classification) → `dispatched = false` + the error handed to the same-tick acquisition consult on the fresh budget.
- Classify inside `reconcile_event` at both internal teardown sites (gated on cancellation), via a private helper emitting `start_error` transient/permanent; error values and control flow unchanged.
- Fix the `SuccessDelegateConsumer::start` fault-consumption bug (harness only) and prove the shutdown test is no longer vacuous.
- Delta spec: MODIFIED "Delegate task failures are classified" (four existing scenario headers preserved verbatim), ADDED "Leadership task runs a bounded step down on reconciliation error exits". Narrow README clarification in `crates/components/camel-master`.

Affected crates: `camel-master` only (`src/supervision.rs`, `src/leadership.rs`, `src/tests.rs`, `src/tests/lease_step_down.rs`, `README.md`). `camel-api` is untouched.

## Acceptance criteria

- Every `reconcile_event` error exit ends the leadership task through the tail; a reconciliation error that terminates the task is the task's result and `stop()` propagates it exactly when the task is already finished at `stop()`'s sample point (taken after the stop cancels the task); the step-down acknowledgement count is 1 in every exit test (1–8).
- A transient stale-stamp drain failure admits the same-tick consult on the fresh budget. Cancellation regimes: observed at or before the post-teardown classification decision, it admits no replacement create and no classification; arriving after that decision but before the stale-stamp retry check, it skips the consult and any replacement create and the task exits through the tail without an error while the recorded `start_error` stands; past that check the acquisition path proceeds without another token check, and the classification stands.
- Both internal teardown sites classify exactly once per failed delegate task, never during cancellation.
- `delegate_error_during_shutdown_is_not_classified` is proven non-vacuous with mutation evidence on the fixed harness.

## Risk budget

Single-crate behavioral change, no public API change. Acceptable: supervision-loop reordering inside `camel-master`. Out of bounds: `camel-api` platform semantics, elector implementations, retry-policy shape changes.
