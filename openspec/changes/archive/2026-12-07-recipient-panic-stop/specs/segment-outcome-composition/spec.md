## MODIFIED Requirements

### Requirement: Panicked parallel branch classification

The normative subjects of this requirement are the parallel-mode
OutcomePipeline Segments `split` and `multicast`: a fragment or branch whose
sub-pipeline panics SHALL be treated as a branch that executed and returned
`Failed`. The panic SHALL be mapped to a representative
`CamelError::ProcessorError` identifying the panicked branch (a
segment-scoped message naming the branch index, e.g. `multicast branch {idx}
panicked` or `split branch {idx} panicked`, is the established form; the
contract is branch identification, not literal wording). The panicked branch
SHALL count as a failed branch in the Segment's failure accounting and
failure policy, and a non-empty all-panicked run SHALL report `Failed`, not
`Completed` (ADR-0058: a panic is zero-success attempted work and MUST NOT
launder to success). A panicked branch SHALL NOT be silently dropped from the
outcome, the accounting, or the representative-error selection.

For parallel `split` specifically, whose failure policy has no
partial-success aggregation: with no `Stopped` fragment present, any failed
fragment — returned `Failed` or panicked — fails the split, and the
representative error SHALL be selected by branch index after the index sort
(lowest failed fragment's index with `stop_on_exception=true`; highest with
`stop_on_exception=false`, the LastWins rule). A parallel `split` SHALL NOT
report `Completed` built from surviving fragments when another fragment
panicked. A `Stopped` fragment retains its precedence over a panicked one
(intentional halt per ADR-0025 §3, lowest branch index in parallel mode).

**`recipient_list` panic and `stop_on_exception` (owner decision OD-2, bd
rc-u1cak.2 — BREAKING behaviour change).** A panicking parallel recipient is
a failed recipient. The panic SHALL map to the established
`CamelError::ProcessorError` classification (`recipient task panicked`; the
contract is the classification, not literal wording). The two
`stop_on_exception` modes govern what that failure does:

- With `stop_on_exception=true`, the panic SHALL trigger the same early
  termination as an ordinary recipient error, and fail-fast takes precedence
  over the partial-success rules of the zero-success requirements: the
  outstanding recipient tasks SHALL be aborted (abort requested without
  waiting for their cleanup) and the first failure observed by the drain
  loop SHALL be returned — the run SHALL NOT report `Ok` when a recipient
  panicked. The **primary failure** (the first failure — ordinary error or
  panic — observed by the drain loop) SHALL be preserved: a panic observed
  later SHALL NOT replace an already-returned ordinary error, and an
  observed panic is returned even if other recipients completed earlier
  (their results are discarded).
- With `stop_on_exception=false`, today's behaviour is unchanged: the
  panic-mapped error participates as an ordinary recipient failure
  (representative error and zero-success accounting per the zero-success
  invariant), remaining recipients continue, and a run with at least one
  success MAY report `Ok`; on zero successes the canonical
  `Err(last_error)` carries the last observed failure, which may be a
  panic-mapped error.

In BOTH modes, a recipient task cancelled by the fail-fast `abort_all` (a
non-panic `JoinError`) is NOT a panic, SHALL NOT be classified or reported
as one, and SHALL NOT enter the failure accounting as a failure.

Containment applies to unwinding panics escaping the parallel fragment
sub-pipelines: for `split` and `multicast` the caller SHALL receive a
`PipelineOutcome`, not an unwinding panic; for `recipient_list` under
`stop_on_exception=true` the caller SHALL receive an `Err` carrying the
first observed failure's classification (the panic classification when the
panic is the first failure), not an unwinding panic, and the panic SHALL NOT
be laundered into an `Ok` partial result; under `stop_on_exception=false`
the caller receives the unchanged mode behaviour above. This
`recipient_list` guarantee covers recipients whose tasks were started
(spawned): a recipient endpoint that was resolved but NOT yet spawned
(still queued behind `parallel_limit`) is dropped by the coordinator
itself on the early return, and a panicking `Drop` of such a queued
endpoint can unwind in the coordinator and prevent the primary error from
being returned — that residual exposure is pre-existing (identical in kind
for the ordinary-error early return), out of scope here, and left to the
coordinator-`catch_unwind` work (C23, rc-41p3f.2).
Task cancellation (e.g. a pre-start gate skipping not-yet-started fragments
after a `Stopped` fragment was recorded, or a recipient task cancelled by the
fail-fast `abort_all`) is NOT a panic and remains excluded from failure
accounting. An aborting panic (a panic inside a destructor during unwind)
terminates the process and cannot produce a `PipelineOutcome` or a `Result`.
(Generalization of the multicast-scoped clause introduced by bd rc-f88o;
split coverage added by bd rc-u1cak.1; `recipient_list`
`stop_on_exception` rule per owner decision OD-2, bd rc-u1cak.2.)

#### Scenario: split parallel mixed completed and panicked fragments return Failed

- **GIVEN** a parallel `split` Segment with `stop_on_exception=false` over
  three fragments whose sub-pipeline completes fragments 0 and 2 and panics
  on fragment 1
- **WHEN** the split runs
- **THEN** the outcome is `Failed` carrying the representative
  `ProcessorError` `split branch 1 panicked` (highest failed index, LastWins
  after the index sort), and is NOT `Completed` built from the surviving
  fragments

#### Scenario: split parallel all-fragments-panicked returns Failed with the representative error

- **GIVEN** a parallel `split` Segment with `stop_on_exception=false` whose
  fragment sub-pipelines all panic
- **WHEN** the split runs
- **THEN** the outcome is `Failed` carrying the highest-index panicked
  fragment's representative `ProcessorError` (LastWins after the index
  sort), and is NOT `Completed(_)` and NOT `Stopped(_)`

#### Scenario: split Stopped fragment wins over a panicked fragment

- **GIVEN** a parallel `split` Segment where fragment 1's sub-pipeline
  panics and fragment 0 returns `Stopped(ex)` — both fragments executed
  (both passed the pre-start gate; the panicked fragment's representative
  `Failed` is present in the branch results; either fragment may complete
  its outcome first, and the outcome is order-agnostic because the
  intentional halt always wins)
- **WHEN** the split runs
- **THEN** the outcome is `Stopped(ex)` (intentional halt wins per ADR-0025
  §3, lowest branch index), and is NOT `Failed(_)` and NOT `Completed(_)`

#### Scenario: parallel recipient_list with stop_on_exception=true aborts the rest when a recipient panics

- **GIVEN** a parallel `RecipientListService` with `stop_on_exception=true`
  over two recipients: one that panics immediately and one slow recipient
  that would complete successfully
- **WHEN** `call(exchange)` is invoked and the panic reaches the drain loop
- **THEN** the result is `Err(CamelError)` carrying the
  `recipient task panicked` classification, the slow recipient is aborted
  before completing (a drop-guard probe records no completion), and the
  result is NOT `Ok` built from the surviving recipient's partial result

#### Scenario: parallel recipient_list with stop_on_exception=false is unchanged by a panicking recipient

- **GIVEN** a parallel `RecipientListService` with `stop_on_exception=false`
  where one recipient panics and another slow recipient completes
  successfully
- **WHEN** `call(exchange)` is invoked
- **THEN** the result is `Ok` built from the successful recipient(s) — the
  panic-mapped error participates only in the zero-success accounting and
  does not fire because at least one success exists — and the slow recipient
  completes; a run in which every recipient panics still reports `Err` via
  the zero-success invariant

#### Scenario: an ordinary error observed before the panic is preserved as the returned failure

- **GIVEN** a parallel `RecipientListService` with `stop_on_exception=true`
  where one recipient returns `Err(error)` immediately and another would
  panic later in its execution
- **WHEN** `call(exchange)` is invoked and the ordinary error reaches the
  drain loop first
- **THEN** the result is `Err` carrying that ordinary error (the
  primary/first failure), and NOT the panic classification; the
  later-panicking task is aborted by the fail-fast `abort_all` and never
  reported as a panic

#### Scenario: a recipient task cancelled by abort_all is not reported as a panic

- **GIVEN** a parallel `RecipientListService` with `stop_on_exception=true`
  where an ordinary recipient error triggers `abort_all` while another
  recipient task is still pending
- **WHEN** `call(exchange)` is invoked
- **THEN** the returned error is the ordinary error; the cancelled task's
  non-panic `JoinError` is excluded from panic classification (the explicit
  cancellation arm stays separate from the `is_panic` guard)
