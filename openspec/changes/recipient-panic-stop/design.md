# Design: recipient-panic-stop

## Approach

Minimal native change in the parallel `JoinSet` drain loop of
`RecipientListService::call` (`crates/camel-processor/src/recipient_list.rs:97-129`).
Today the `Err(join_err) if join_err.is_panic()` arm only records
`last_parallel_error` (the ADR-0058 zero-success guard), so under
`stop_on_exception=true` the remaining recipients keep running and the call can
return `Ok` with a partial result. Per owner decision **OD-2 (bd rc-u1cak.2)**,
a panicking recipient is a failed recipient: the panic arm gains the same
fail-fast branch the ordinary-error arm has:

```rust
Err(join_err) if join_err.is_panic() => {
    let err = CamelError::ProcessorError(format!(
        "recipient task panicked: {join_err}"
    ));
    if config.stop_on_exception {
        join_set.abort_all();
        return Err(err); // fail-fast: first failure observed wins
    }
    last_parallel_error = Some(err); // unchanged stop_on_exception=false path
}
Err(_) => {} // Cancellation (JoinSet abort); ignore — never reported as panic
```

The explicit `is_panic` guard arm and the separate catch-all cancellation arm
are preserved exactly as the order requires: a task cancelled by `abort_all`
(a non-panic `JoinError`) is never classified as a panic. Error classification
keeps the `"recipient task panicked"` wording. Primary/first failure
preservation works as it does for errors: whichever failure (ordinary error or
panic) is observed first by `join_next` is returned; a later one is never
observed. The `stop_on_exception=false` path is byte-identical to today; the
zero-success guard below the loop is untouched; success-path result ordering
(completion order) and aggregation are untouched. The sequential arm is not
modified (no `JoinError` exists there).

## Destructor safety (order deliverable 2)

The spike (p3@eecc97b52) had to move the endpoint `Drop` inside
`catch_unwind` because its cooperative coordinator polled branch futures
inline — an endpoint `Drop` panicked in the coordinator itself. **Main does
not have that shape for started recipients**: every endpoint is moved into a
spawned task (`join_set.spawn(async move { endpoint.ready().await?.call(cloned).await })`),
so the tokio task boundary is the containment — a first panic in the task
(body panic, `Drop` panic on clean completion, `Drop` panic at
abort-cancellation) is caught by tokio and surfaces as a `JoinError`; it can
neither escape the coordinator nor launder the outcome to `Ok` (the fix
returns `Err` on the fail-fast path; the zero-success guard covers
`stop_on_exception=false`). No `catch_unwind` is added here.

Residual exposures, documented and out of scope:
- A `Drop` panic **during the unwind of a body panic** is a double panic and
  aborts the process — not containable by any coordinator; the spec's existing
  aborting-panic clause excludes it. Only C23's in-task `catch_unwind` helper
  (rc-41p3f.2) prevents the unwind from starting.
- Endpoints **not yet spawned** (still held by `iter` when the coordinator
  early-returns) drop in the coordinator. That exposure is pre-existing and
  identical in kind for the ordinary-error early return on main today; the
  panic early return makes it newly reachable from a panic (not only from an
  error), but does not widen the class. Fixing it is coordinator-`catch_unwind`
  territory (C23).
- The sequential arm awaits endpoints inline; its destructor exposure is
  pre-existing and unchanged by this mission.

Terminology: ADR-0058's glossary defines **representative error** (the
last observed failure on the non-fail-fast zero-success path); **primary
failure** (the first failure — ordinary error or panic — observed by the
drain loop under fail-fast) is a term defined by this change's spec delta.
This change touches only which failures terminate the
loop; the selection orders are untouched.

Tests pin the contained cases: a `Drop`-panicking endpoint (guarded with
`std::thread::panicking()` so it never double-panics) that completes its body
must fail the run under `stop_on_exception=true` (a panicked recipient is a
failed recipient — never laundered to `Ok`), and one aborted mid-run must not
abort the process nor replace the primary error.

## Affected crates

- `camel-processor`: the panic arm of the parallel drain loop in
  `recipient_list.rs` + unit tests in the file's existing `#[cfg(test)] mod
  tests` (module-established pattern). No other crate; no `camel-api` change;
  no new dependencies.

## Architecture boundaries

Runtime/DSL/Components/Languages/Functions untouched — data-plane EIP fix
inside the Processor context. No new port, adapter, or load-time rejection.
`multicast` and `split` behaviour explicitly untouched (both pinned by
rc-f88o / rc-u1cak.1); result ordering and aggregation untouched.

## Spec delta strategy

`segment-outcome-composition`: **MODIFIED** requirement "Panicked parallel
branch classification". The recipient_list carve-out ("`recipient_list`
satisfies the zero-success invariant through its Tower
`Result → PipelineOutcome` adapter and retains its own panic policy") is
replaced by the approved rule: recipient_list's parallel mode treats a
panicking recipient as a failed recipient — under `stop_on_exception=true` it
triggers early termination (abort the outstanding recipients, return the panic
error, primary/first failure preserved); under `stop_on_exception=false` the
panic-mapped error participates as an ordinary recipient failure (representative
error / zero-success accounting, unchanged). Non-panic task cancellation
remains excluded from panic classification. Containment for recipient_list is
stated at its boundary: the caller SHALL receive a `Result`, not an unwinding
panic. ADDED scenarios: (a) `stop_on_exception=true`, panicking recipient
among completing ones → `Err` naming the panic, remaining recipients
cancelled; (b) `stop_on_exception=false` → unchanged partial-success /
zero-success behaviour with a panic present; (c) ordinary error observed
before the panic → the ordinary error is returned (primary preserved); (d)
cancelled-by-abort task not reported as a panic.

## Test design (deterministic, no completion-order races)

Unit tests stay INLINE in `recipient_list.rs` `mod tests` — a deliberate
choice named here: the file already carries a ~780-line inline test module
(the file's established pattern; the sibling-module pattern
(`multicast_segment_tests.rs`) belongs to files that chose it from the
start), and keeping the panic/stop pins next to the behaviour they pin is
the smaller diff. New tests use `#[tokio::test(flavor = "multi_thread")]`
deliberately (the existing parallel tests use the default current_thread
flavor): worker-thread execution matches production parallel mode and keeps
the panicking task's unwind off the test's own thread, so a detonation can
never interact with the test task's `std::thread::panicking()` state.
Synchronization
via oneshot channels and detonation flags; every call is wrapped in
`tokio::time::timeout` so no arrangement can hang; failure assertions print
the actual result and probe values so the pre-fix run documents itself.
Distinct mock URIs guarantee distinct endpoint instances (the endpoint
pipeline cache returns a cached clone per URI).

- `parallel_stop_on_exception_panicking_recipient_aborts_the_rest` —
  **the regression; fails on main with the before-behaviour visible**:
  three recipients, `parallel_limit(2)`, `stop_on_exception=true`:
  `mock:slow` (sends `started`, then awaits a release oneshot; its body
  records `completed` when it finally returns `Ok`, and holds a
  future-local `DropGuard` that stores `dropped_incomplete` when dropped
  without having completed),
  `mock:panic` (awaits a test-held `fire` oneshot, then panics — GATED on
  the test: on a multi_thread runtime an un-gated panic can be polled and
  observed before `mock:slow` is ever polled, tokio 1.54.1 LIFO slot
  ordering, which would make the fixed coordinator `abort_all()` before
  `started` is sent and time the test out; measured 61/200 misses un-gated,
  0/200 with the gate),
  `mock:probe` (queued behind the limit; its body releases `mock:slow`'s
  oneshot). Act: await `started` (2s timeout, `.expect`), fire the panic,
  await the result (5s timeout). On main: the panic only feeds the
  zero-success guard, the
  coordinator refills the freed slot by spawning `mock:probe`, which releases
  `mock:slow`, which completes — the call returns `Ok` and `completed == true`
  (the assertion failure prints both). After the fix: the panic aborts the
  rest and returns `Err` naming `"recipient task panicked"`; `mock:probe`
  never spawns, `mock:slow` never completes (`completed == false`,
  `dropped_incomplete == true` — the drop-guard probe the spec names,
  proving abort rather than mere non-completion).
  THEN: `Err(CamelError::ProcessorError(msg))` with
  `msg.contains("recipient task panicked")` AND `completed == false`.
- `parallel_panic_and_error_race_first_failure_wins` — preservation:
  `mock:err` returns `Err("boom")` immediately; `mock:slow-panic` sends
  `started`, then awaits a release oneshot that is never sent (it would
  panic after it); `stop_on_exception=true`. THEN: `Err` message is
  `"boom"` — the first failure observed (the primary failure) wins; the
  aborted slow-panic task is never reported as a panic.
- `parallel_stop_on_exception_false_panicking_recipient_others_complete` —
  unchanged path: `mock:slow-ok` awaits a release oneshot the test sends
  after a yield window, records `completed`, returns `Ok`;
  `mock:panic` panics immediately; `stop_on_exception=false`. THEN: `Ok`
  (≥1 success) and `completed == true`; all-panic still fails via the
  existing ADR-0058 test.
- `parallel_panicking_endpoint_drop_does_not_escape_and_does_not_launder_ok` —
  containment + regression: `mock:bomb-ok` (unique URI) is a processor whose
  body ARMS a `DropBomb` as a local of the returned future — the armed bomb
  exists only inside the running task, never on the endpoint instance itself
  (the endpoint pipeline cache clones the endpoint on insert, so a
  Drop-armed endpoint would let the cached clone detonate outside the task
  at service drop). The bomb's `Drop` sets a `detonated` flag BEFORE
  panicking, and only when `!std::thread::panicking()` (never double-panics
  during unwind). `mock:bomb-ok`'s body returns `Ok`. Paired with
  `mock:ok` (plain success), `stop_on_exception=true`. After the fix the
  bomb task's termination is `JoinError(is_panic)` whichever task
  `join_next` observes first (the future's locals drop as the async block
  completes, before the output is published), so the outcome is
  deterministically `Err` naming `"recipient task panicked"`.
  On main: the bomb is recorded, `mock:ok` completes, and the call returns
  `Ok` with the partial result (the assertion failure shows the laundering).
  The test also awaits `detonated == true` (with timeout) to prove the
  destructor actually ran inside the task — the containment was exercised,
  not skipped. The `Drop` panic is contained by the task boundary and does
  not launder the outcome to `Ok`.
- `parallel_aborted_panicking_drop_does_not_abort_the_process` — containment
  under abort, gated on start: `mock:bomb-slow`'s body sends `started`, arms
  the same task-local `DropBomb` (flag + `!std::thread::panicking()` guard),
  then awaits a release oneshot never sent; its endpoint `Drop` is harmless.
  `mock:err` awaits the bomb's `started` signal before returning
  `Err("boom")`, so the bomb is genuinely running (not pre-start) when the
  fail-fast abort fires; the abort drops the future inside the task, the
  bomb detonates there (a first panic, contained at the task boundary).
  THEN: `Err("boom")` returned (the primary failure is preserved),
  `detonated == true` observed via await, process did not abort, call
  completed within the timeout.
- `parallel_success_results_follow_completion_order` — ordering pin via the
  limit-refill mechanics, which already gate B on the drain loop observing
  A: `parallel_limit(1)`, recipients `mock:a` (`Ok("A")` immediately) and
  `mock:b` (`Ok("B")` immediately). With the limit of 1, `b` is not even
  spawned until `join_next` has observed and pushed `a`'s result, so the
  completion order is deterministic by construction — no body-side
  signaling (on a multi-thread runtime a waken task can complete before the
  predecessor's result is published to the `JoinSet`). `CollectAll`,
  success path. THEN: aggregated body order is `["A","B"]` (completion
  order), unchanged by the fix.

All pre-existing tests must stay green unchanged (they pin the
`stop_on_exception=false` behaviour, the zero-success guard, and the
representative-error order).

## Docs and compatibility

Approved BREAKING behaviour change (OD-2): a route that relied on a panicking
recipient NOT stopping the others under `stop_on_exception=true` now fails the
call at the panic; migration is `stop_on_exception=false` (the default).
Documentation: breaking-change notes (jms.md §Producer style: old behaviour →
new behaviour → migration) in `docs/src/yaml-dsl/step-verbs/routing.md`
(`recipient_list` field table only — the multicast/scatter_gather rows are NOT
touched) and `docs/src/eip/recipient-list.md`;
`crates/camel-processor/CONTEXT.md` recipient_list row updated. Squash-merge
commit: `fix(processor)!:` subject + `BREAKING CHANGE:` footer (old behaviour,
new behaviour, migration) so `cargo xtask changelog --check` passes. ste-writing
skill applied to all docs prose; mdbook build + test must exit 0.
