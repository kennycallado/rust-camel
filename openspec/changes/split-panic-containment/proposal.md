# Proposal: split-panic-containment

## Why

A parallel `SplitSegment` (`SplitterConfig::parallel(true)`) whose fragment
sub-pipeline panics loses that fragment silently: `split_segment.rs` drains the
`JoinSet` with `if let Ok((idx, Some(o))) = res`, so the `JoinError` produced by
a panicking branch is discarded. The fragment contributes no outcome, no
discarded-failure accounting, and no `last_error`; the split reports success
built from the surviving fragments. **Data is lost while the route reports
success.** This is bd rc-u1cak.1 (p1 bug), reproduced on main.

The contract already exists: `segment-outcome-composition` defines the
panicked-branch classification for `multicast` (bd rc-f88o, ADR-0058) — a
panicking parallel branch maps to a representative
`CamelError::ProcessorError` identifying the branch, counts toward
discarded-failure accounting, is eligible as `last_error`, and an all-panicked
run fires the zero-success guard. `multicast_segment.rs` and
`recipient_list.rs` implement it. `split` is the remaining parallel EIP with
the pattern; the clause is multicast-scoped today, which is why the bug
survived review.

## What Changes

- **Code** (`crates/camel-processor/src/split_segment.rs`): in the parallel
  arm, wrap each branch's body execution (with its Stop CAS inside the caught
  future) in `AssertUnwindSafe(..).catch_unwind()`; a panic payload maps to
  `Failed(CamelError::ProcessorError("split branch {idx} panicked"))` with
  `mem::forget(payload)` (no second panic from payload Drop), mirroring
  `multicast_segment.rs`. Non-panic paths unchanged: `Some(outcome)` behaves as
  today; `Stopped` keeps lowest-branch-index CAS precedence.
- **Spec delta** (`segment-outcome-composition`): generalize the panicked-branch
  classification into a segment-wide requirement covering parallel `split`
  (stated once, not duplicated per segment), with split scenarios: (a) mixed
  completed and panicked fragments return `Failed` (split has no
  partial-success aggregation), (b) all-fragments-panicked returns `Failed`
  with the representative `ProcessorError`, (c) a `Stopped` fragment present
  alongside a panicked one (Stopped still wins).
- **Audit** (no code change): classify every other task-spawn/join site in
  `camel-processor` against the same defect class; result recorded in
  design.md.
- **Out of scope**: multicast/recipient_list behavior (contracts pinned), branch
  ordering, `parallel_limit`, aggregation semantics, the `Stopped` path,
  sequential split (no `JoinError` exists there), cooperative mode, and the
  audited non-split sites (fixes only via separate bd follow-ups).

## Acceptance criteria

- Without a `Stopped` fragment, a parallel split with any failed fragment —
  returned `Failed` or panicked — reports `Failed` carrying the error the
  EXISTING index policy selects (lowest failed index under
  `stop_on_exception=true`, highest under `stop_on_exception=false`); the
  panic's representative
  `ProcessorError("split branch {idx} panicked")` is asserted exactly when
  the panicked branch wins that selection. Never a `Completed` built from
  survivors while a fragment panicked.
- All-panicked parallel split returns `Failed` with the representative error.
- A `Stopped` fragment alongside a panicked fragment propagates `Stopped`.
- No unwinding panic escapes the parallel fragment sub-pipelines: the caller
  always receives a `PipelineOutcome`, never an abort.
- `openspec validate split-panic-containment --type change` passes; delta spec
  gates the behavior.

## Risk budget

Low: the fix mirrors an already-blessed, already-shipped implementation
(multicast, rc-f88o). Risk concentrated in test design (async timing); tests
use deterministic arrangements (sorted-by-index representative selection, CAS
Stop precedence), not completion-order races.

Affected crates: `camel-processor` (only). bd: rc-u1cak.1.
