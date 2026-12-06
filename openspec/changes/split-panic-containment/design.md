# Design: split-panic-containment

## Approach

Mirror the already-blessed multicast panic arm inside `SplitSegment::parallel_split`
(`crates/camel-processor/src/split_segment.rs`):

1. Move the branch body execution — **including the Stop CAS** — into an inner
   `async` block. Keeping the CAS inside the caught future preserves the
   `Stopped` lowest-branch-index precedence (spec §5.2.2): a `Stopped` branch is
   observed before any unwind mapping, exactly as multicast does.
2. Wrap it in `AssertUnwindSafe(outcome).catch_unwind()`. The catch lives
   **inside** the spawned task so the branch index survives (a dropped
   `JoinError` loses it).
3. On `Err(panic_payload)`: produce
   `PipelineOutcome::Failed(CamelError::ProcessorError(format!("split branch {idx} panicked")))`
   and `std::mem::forget(panic_payload)` — forgetting avoids a second panic
   from the payload's `Drop` outside `catch_unwind`, which would recreate the
   dropped-`JoinError` defect. No timeout wrapper: split has no per-branch
   timeout field, so only the plain-await arm is needed (multicast's timeout
   arm has no split counterpart).
4. Non-panic paths untouched: `Ok(outcome)` flows through the existing
   pre-start gate, semaphore arm, CAS bookkeeping, and aggregation verbatim.
   `Some(outcome)` behavior is byte-identical; sequential split is not touched
   (no `JoinError` exists there — the panic would propagate synchronously, and
   containment is only specified for parallel branches).

No new selection logic is needed: the drain loop already sorts results by
branch index, so the panicked branch's representative `Failed` joins the
existing failure policy — `stop_on_exception=true` propagates the lowest-index
`Failed`; `stop_on_exception=false` propagates the last-seen (highest-index)
error. Note split's failure policy (unchanged): unlike multicast, split has no
partial-success aggregation — any failed branch, including a panicked one, is
eligible as `last_error` and fails the split; surviving fragments' outputs are
not laundered into success. The fix converts "panicked branch invisible" into
"panicked branch = failed branch", which is exactly the defect.

## Affected crates

- `camel-processor`: `split_segment.rs` parallel arm + unit tests in the file's
  existing `#[cfg(test)] mod tests` (the split module's established pattern).
  No other crate, no `camel-api` change.

## Architecture boundaries

Runtime/DSL/Components/Languages/Functions untouched — this is a data-plane
EIP fix inside the Processor context. No new port, adapter, or load-time
rejection. The `Stopped` path, `parallel_limit` semaphore, pre-start gate,
fragment metadata stamping, and aggregation are explicitly out of scope.

## Spec delta strategy

**Generalize, don't duplicate** (mission order): the panicked-branch
classification paragraph currently embedded in the multicast requirement moves
up conceptually into a segment-wide ADDED requirement
("Panicked parallel branch classification") covering every governed parallel
Segment (`multicast`, `split`; `recipient_list` reaches it via its adapter).
The MODIFIED multicast requirement keeps all its scenarios and references the
generalized requirement instead of embedding the rule. Split scenarios added:
(a) mixed completed and panicked fragments return `Failed` (split's policy has
no partial-success aggregation), (b) all-fragments-panicked returns `Failed`
with the representative `ProcessorError`, (c) `Stopped` present alongside a
panicked fragment (Stopped wins).

## Test design (deterministic, no completion-order races)

Unit tests in `split_segment.rs` `mod tests`, `multi_thread` tokio flavor
(JoinSet::spawn needs it; existing parallel tests use the same). Test names:

- `parallel_split_panicked_branch_is_failed_not_silent_drop` —
  **Reproduction**: 3 fragments, fragment 1's body panics, fragments 0/2
  complete, `stop_on_exception=false` → outcome is `Failed` carrying
  `"split branch 1 panicked"`; NOT `Completed` built from two fragments.
- `parallel_split_all_fragments_panicked_returns_representative_failed` —
  2 fragments both panic, `stop_on_exception=false` → `Failed` with the
  highest-index representative (LastWins after sort): `"split branch 1
  panicked"`.
- `parallel_split_stopped_wins_over_panicked_branch` —
  **Signal-before-panic arrangement** so BOTH fragments provably execute
  (otherwise the pre-start gate can skip the panicker after Stop is recorded
  and the test passes vacuously): BOTH bodies await the same 2-party barrier
  after their pre-start gates; fragment 1 signals nothing separately — the
  barrier IS the rendezvous — then sets `frag1_ran` and panics with no
  intervening await; fragment 0 returns `Stopped(ex)` with a distinct body.
  EITHER task resumes first; the panic may precede or follow fragment 0's
  Stop-CAS record, and the final `stopped_seen` check makes `Stopped` win
  regardless. The test bounds `run` with a 5s test-only timeout so a
  rendezvous failure fails loudly instead of hanging. Assert NOT `Failed`,
  NOT `Completed`, AND `frag1_ran`.
- `parallel_split_fail_fast_propagates_lowest_index_panic` — fragment 0
  panics, fragment 1 returns a normal `Failed` with distinct text,
  `stop_on_exception=true` → `Failed` carrying `"split branch 0 panicked"`.
  Two DISTINCT failures prove index selection, not just "any Failed wins".
- Every test asserts the caller receives a `PipelineOutcome` — no unwinding
  panic escapes the parallel fragment sub-pipelines.

## Non-split JoinSet audit (bd scope)

Audited every task-spawn/join site in `camel-processor` (bd rc-u1cak.1 scope
item; production sites, test-only spawns excluded):

- **True defect class (panic laundered into caller-visible success)**: only
  `split_segment.rs` parallel drain loop (pre-fix `:320-324`) — the defect
  this change fixes; post-fix the catch sits at `:329` and the drain keeps
  its cancel-only meaning.
- **Affected variants (silent truncation / clean shutdown report), OUT OF
  SCOPE — filed as bd follow-up rc-fl5kn**: `tar_splitter.rs:364` and
  `zip_splitter.rs:130` (detached `spawn_blocking` feeding an mpsc; a reader
  panic drops the sender, the drain observes clean end-of-stream, entries are
  silently lost); the resequencer shutdown joins — actor handle awaited at
  `resequencer/mod.rs:426` with `let _ =` (both deadline-elapsed and panic
  `JoinError` discarded; handles stored at `:209`), post-driver handle
  awaited at `resequencer/mod.rs:460-466` where only deadline expiry is
  logged and `Ok(Err(JoinError))` from a panic in the user continuation is
  silently ignored (handle stored at `:236`) — shutdown reports success while
  buffered exchanges may be lost. `aggregator.rs` timeout handles are ALSO
  an out-of-scope shutdown variant, not detached-safe: `shutdown_inner`
  (`aggregator.rs:429-458`) awaits every timeout-task `JoinHandle` with a 5s
  deadline and discards the results (`let _ = handle.await`), so a panic in
  a timeout task is invisible at shutdown (handles registered at
  `aggregator.rs:1041`).
- **SAFE / cancel-only / structurally impossible**: `multicast_segment.rs`
  (panic contained per rc-f88o), `recipient_list.rs` (`is_panic()` mapped),
  `aggregator.rs:553` sweep handle (detached, aborted at shutdown, never
  observed — no per-exchange success laundered), `resequencer/stream.rs:204`
  and `batch.rs:298` (detached, no JoinError read),
  `tar_splitter.rs:298` (JoinError mapped to
  `err_malformed_archive`), `wire_tap.rs` (fire-and-forget tap by design,
  ADR-0012), `streaming_split_segment.rs` (no spawn sites).

## References

- ADR-0058 (zero-success guard), ADR-0025 (outcome-aware EIPs, Stop CAS),
  ADR-0024 (PipelineOutcome). Precedents: rc-f88o (multicast panic arm),
  rc-20yn / rc-b41j (recipient_list), bd rc-u1cak.1 (this defect).
- Mirrors `multicast_segment.rs:178-249` (caught future incl. CAS; panic arm
  with `mem::forget`).
