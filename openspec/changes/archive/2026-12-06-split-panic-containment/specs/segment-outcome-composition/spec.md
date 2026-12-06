## ADDED Requirements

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
`recipient_list` satisfies the zero-success invariant through its Tower
`Result → PipelineOutcome` adapter and retains its own panic policy (its
panic-mapped error participates as an ordinary recipient failure; this
requirement does not restate it).

Containment applies to unwinding panics escaping the parallel fragment
sub-pipelines: the caller SHALL receive a `PipelineOutcome`, not an
unwinding panic. Task cancellation (e.g. a pre-start gate skipping
not-yet-started fragments after a `Stopped` fragment was recorded) is NOT a
panic and remains excluded from failure accounting. An aborting panic
terminates the process and cannot produce a `PipelineOutcome`.
(Generalization of the multicast-scoped clause introduced by bd rc-f88o;
split coverage added by bd rc-u1cak.1.)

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

## MODIFIED Requirements

### Requirement: multicast zero-success operational failure returns Failed

`multicast` (the parallel OutcomePipeline sibling of `recipient_list`) is
governed by two coordinated rules, reconciling it with `recipient_list`
(this requirement supersedes the earlier text that declared partial success
out of scope; bd rc-b41j):

1. **Zero-success operational failure.** When at least one branch executed,
   zero branches returned `Completed`, AND no branch returned `Stopped`,
   the multicast SHALL report `Failed(last_error)` (per the parallel
   last-error determinism requirement).
2. **Partial-success aggregation.** When `stop_on_exception=false`, at
   least one branch returned `Completed`, and no branch returned
   `Stopped`, the multicast SHALL report
   `Completed(aggregator applied to the successful branches' outputs only)`.
   The `Failed` branch outputs are discarded. This mirrors
   `recipient_list` partial-success semantics and Apache Camel
   `stopOnException=false` behavior. A warn-level log with the
   discarded-failure count is best-effort observability. Its emission is an
   implementation concern, not a normative clause of this requirement.

When at least one branch returns `Stopped`, multicast SHALL propagate
`Stopped(exchange)` as an intentional halt (ADR-0025 §3). This is NOT an
operational failure and SHALL NOT be reported as `Failed` or `Completed`.
With `stop_on_exception=true`, the existing fail-fast behavior is
unchanged: the first `Failed` branch (lowest branch index in parallel
mode) propagates.

**Panicked branch classification (bd rc-f88o).** Multicast's parallel mode
is governed by the `Panicked parallel branch classification` requirement: a
branch whose sub-pipeline panics — including a panic inside the per-branch
timeout window before the timeout elapses — maps to a branch-identifying
representative `CamelError::ProcessorError`, counts toward the
discarded-failure accounting of rule 2, and an all-panicked run fires the
zero-success guard of rule 1.

#### Scenario: multicast sequential all-branches-failed returns Failed

- **GIVEN** a sequential `multicast` Segment with two branches whose
  sub-pipelines both return `Failed(error)` and no branch returns
  `Stopped` or `Completed`
- **WHEN** the multicast runs
- **THEN** the outcome is `Failed(error)` carrying the iteration-last error,
  and is NOT `Completed(original)` and NOT `Stopped(_)`

#### Scenario: multicast parallel all-branches-failed returns Failed

- **GIVEN** a parallel `multicast` Segment with two branches whose
  sub-pipelines both return `Failed(error)` and no branch returns
  `Stopped` or `Completed`
- **WHEN** the multicast runs
- **THEN** the outcome is `Failed(error)` carrying the highest-branch-index
  error (branch-index LastWins, per the parallel last-error determinism
  requirement), and is NOT `Completed(original)` and NOT `Stopped(_)`

#### Scenario: multicast with a Stopped branch propagates Stopped over Completed and Failed

- **GIVEN** a `multicast` Segment with branches where at least one returns
  `Stopped(ex_b)` (other branches may return `Completed` or `Failed`)
- **WHEN** the multicast runs
- **THEN** the outcome is `Stopped(ex_b)` (intentional halt wins per ADR-0025
  §3), and is NOT `Failed(_)` and NOT `Completed(_)`

#### Scenario: multicast sequential partial success aggregates successful branches only

- **GIVEN** a sequential `multicast` Segment with `stop_on_exception=false`
  and two branches where branch 0 returns `Completed(ex_a)` and branch 1
  returns `Failed(error)`
- **WHEN** the multicast runs
- **THEN** the outcome is `Completed(aggregator([ex_a]))` built from the
  successful branch only, and is NOT `Failed(error)`

#### Scenario: multicast parallel partial success aggregates successful branches only

- **GIVEN** a parallel `multicast` Segment with `stop_on_exception=false`
  and three branches where branches 0 and 2 return `Completed` and branch 1
  returns `Failed(error)`
- **WHEN** the multicast runs
- **THEN** the outcome is `Completed(aggregator([ex_0, ex_2]))` built from the
  successful branches only (branch-index order), and is NOT
  `Failed(error)`

#### Scenario: multicast parallel panicked branch counts as a failed branch in partial success

- **GIVEN** a parallel `multicast` Segment with `stop_on_exception=false`
  and three branches where branch 0 returns `Completed(ex_a)`, branch 1
  returns `Failed(error)`, and branch 2's sub-pipeline panics
- **WHEN** the multicast runs
- **THEN** the outcome is `Completed(aggregator([ex_a]))` built from the
  successful branch only, both non-successful branches are accounted as
  discarded failures (failed-branch count = 2), and the outcome is NOT
  `Failed(_)`

#### Scenario: multicast parallel all-branches-panicked returns Failed

- **GIVEN** a parallel `multicast` Segment with two branches whose
  sub-pipelines both panic, and no branch returns `Stopped` or `Completed`
- **WHEN** the multicast runs
- **THEN** the outcome is `Failed` carrying the representative
  `ProcessorError` of the highest-branch-index panicked branch
  (branch-index LastWins), and is NOT `Completed(_)` (ADR-0058: a panic
  is zero-success attempted work and MUST NOT launder to success) and NOT
  `Stopped(_)`

#### Scenario: multicast parallel mixed failed and panicked branches report full failure count

- **GIVEN** a parallel `multicast` Segment with `stop_on_exception=false`
  and two branches where branch 0 returns `Failed(error_a)` and branch 1's
  sub-pipeline panics
- **WHEN** the multicast runs
- **THEN** the outcome is `Failed` whose error is branch 1's representative
  panic `ProcessorError` (highest branch index)

#### Scenario: multicast Stopped branch wins over a panicked branch

- **GIVEN** a parallel `multicast` Segment where branch 0 returns
  `Stopped(ex_b)` and branch 1's sub-pipeline panics
- **WHEN** the multicast runs
- **THEN** the outcome is `Stopped(ex_b)` (intentional halt wins per
  ADR-0025 §3), and is NOT `Failed(_)` and NOT `Completed(_)`

#### Scenario: multicast branch panicking inside the timeout window maps to Failed

- **GIVEN** a parallel `multicast` Segment with a per-branch timeout
  configured and a single branch whose sub-pipeline panics before the
  timeout elapses
- **WHEN** the multicast runs
- **THEN** the outcome is `Failed` carrying the representative panic
  `ProcessorError` for that branch, and is NOT `Completed(_)` and NOT a
  silently dropped result
