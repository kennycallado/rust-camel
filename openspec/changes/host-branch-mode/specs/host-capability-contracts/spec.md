## ADDED Requirements

### Requirement: Host-selected branch execution mode

The system SHALL provide, in `camel-api`, a `#[non_exhaustive]` enum
`branch_concurrency::BranchConcurrency` with variants `Tasks` (the `Default`)
and `Cooperative`, carried to the parallel EIPs (`split`, `multicast`,
`recipient_list`) as a task-local read at branch-set construction, selected
once by the host through an independent setting on the execution controller
builder. The mode SHALL NOT be inferred from the presence of an ambient Tokio
runtime: a runtime being present does not decide how branches run. `camel-processor`
SHALL route the branches of all three parallel EIPs through one branch-set
abstraction: under `Tasks` each branch is a spawned Tokio task (`JoinSet`);
under `Cooperative` all branches are polled together from the calling task
(`FuturesUnordered`) and no CPU parallelism is provided — during the poll of a
branch that does not yield, no sibling branch is polled, while async
concurrency (sibling polls interleaved at yield points) is preserved.
Under `Tasks` with no ambient runtime the EIP SHALL return a typed
`CamelError` naming `BranchConcurrency::Tasks` instead of panicking; under
`Cooperative` the branches SHALL run with no runtime present and SHALL NOT
degrade to sequential execution. In both modes the per-EIP contracts are
unchanged from the native baseline: split and multicast aggregates follow
branch index while recipient-list results follow completion order;
`parallel_limit` bounds concurrency without reducing it below demand; a
panicking branch is contained and reported as a failed branch with its index
(or, for recipient list, as a failed recipient participating in the
`stop_on_exception` accounting); dropping the run future cancels the branches.
Early termination is per EIP: for split and multicast, after a branch reports
`Stop`, branches that have not started are skipped and running ones finish,
with the lowest branch index winning, and a failed branch does not close that
gate; for recipient list, with `stop_on_exception` enabled the first failure
observed (error or contained panic) returns at once and the remaining
recipients are cancelled. Cooperative branch disposal and completion SHALL be
panic-safe: cancelling or dropping pending cooperative branches (fail-fast
abort or drop of the run future) SHALL NOT let a panic from a pending
branch's destructor escape the EIP or replace the primary failure, a panic
unwinding out of a cooperative branch's poll (for example a destructor
running when the future's state is destroyed on completion) SHALL be caught
at the branch-set boundary and surfaced through the same branch-failure shape
the `Tasks` arm produces, and a caught panic payload SHALL NOT be given a
second chance to unwind (its drop is not re-thrown); `Tasks`' native mapping
is preserved. The task-local inheritance
difference is a documented contract: spawned branches (Tasks) do NOT inherit
`CANCEL_TOKEN`, `DISPATCH_CANCEL`, `BLOCK_SESSION`, or the direct-call inline
guard, while cooperative branches (Cooperative) polled on the calling task DO
inherit them. Inherited cancellation state is real: cancellation checks that
are skipped in spawned branches run in cooperative ones, and cooperative
visibility of `BLOCK_SESSION` cannot enable an invalid join because a SQL step
joins a transacted block only through its own baked join-scope id (ADR-0101):
a branch SQL step whose baked scope id differs from the visible block
session's scope fails with the scope-mismatch error and never joins, and a
branch SQL step with no baked join scope never joins. The direct-call inline
guard SHALL inherit ancestor hops, not sibling mutations: a cooperative branch
sees the dispatch hops of its ancestors (re-entering an endpoint on its own
ancestor chain is still a cycle error) but not the concurrent hops of sibling
branches (overlapping siblings calling the same endpoint succeed). Guard
bookkeeping is per chain: each fork assigns its children distinct identities,
the nesting-depth limit counts active ancestor-and-own-chain hops (not
siblings'), and a guard removes only the hop identity it stored when it
entered — never a hop derived from the ambient lineage at drop — so dropping
one sibling's guard cannot erase another sibling's cycle protection. The
ADR-0101 lexical load
rejections are unchanged: there is no blanket prohibition of parallel EIPs
inside transacted blocks, and a parallel EIP in a block that reaches no joined
SQL step remains legal in both modes.

#### Scenario: The host selects the mode explicitly

- **GIVEN** an execution controller built with `BranchConcurrency::Cooperative`
- **WHEN** a parallel split runs inside a Tokio runtime
- **THEN** the branches are still polled cooperatively on the calling task
  (the ambient runtime does not override the host's selection)

#### Scenario: Tasks without a runtime is a typed error

- **GIVEN** the host selection is `Tasks` (or unset) and no Tokio runtime is
  ambient
- **WHEN** a parallel EIP constructs its branch set
- **THEN** the EIP fails with a typed `CamelError` whose message names
  `BranchConcurrency::Tasks`, and no panic escapes

#### Scenario: Cooperative is never silently sequential

- **GIVEN** the host selection is `Cooperative` and `N` branches synchronize
  on a rendezvous that releases only when all `N` have started, with
  `parallel_limit` admitting all participants and a bounded give-up so a
  sequential execution fails the rendezvous instead of deadlocking
- **WHEN** the parallel EIP runs the branches with no runtime present
- **THEN** all `N` branches are in flight concurrently (the rendezvous
  releases and peak in-flight equals `N`); the same branches run sequentially
  fail the rendezvous

#### Scenario: Cooperative polls no sibling during a non-yielding poll

- **GIVEN** the host selection is `Cooperative` and one branch performs work
  without yielding
- **WHEN** the parallel EIP runs three branches
- **THEN** no sibling branch is polled during the non-yielding branch's poll
  (sibling polls may happen before and after it) — async concurrency only, no
  CPU parallelism

#### Scenario: Task-local inheritance difference is asserted

- **GIVEN** a task-local marker (standing in for `CANCEL_TOKEN`,
  `DISPATCH_CANCEL`, `BLOCK_SESSION`, or the inline guard) installed around
  the parallel EIP
- **WHEN** each branch reads the marker in `Tasks` mode and in `Cooperative`
  mode
- **THEN** spawned branches observe the marker absent and cooperative branches
  observe it present

#### Scenario: Cooperative sibling disposal cannot launder or replace the primary failure

- **GIVEN** a cooperative host, a recipient list with `stop_on_exception`
  whose branches include one that fails and pending branches whose
  destructors panic when dropped
- **WHEN** the fail-fast abort cancels the pending branches
- **THEN** no destructor panic escapes the EIP and the recipient list returns
  the original branch failure, unchanged from the `Tasks` mapping
- **GIVEN** the same shape with no fail-fast (a split, which reports failures
  only after all branches finish, and a recipient list without
  `stop_on_exception`)
- **WHEN** the EIP's run future is dropped mid-flight with pending branches
  whose destructors panic
- **THEN** no destructor panic escapes the drop (and no result is produced)

#### Scenario: Overlapping cooperative siblings calling the same endpoint succeed

- **GIVEN** a cooperative host and two sibling branches, neither descended
  from a chain that called the endpoint, whose routes reach the same
  `direct:` endpoint and suspend inside it
- **WHEN** the siblings run concurrently on the calling task
- **THEN** both calls succeed (the first sibling's active hop does not reject
  the second), and dropping one sibling's guard leaves the other's cycle
  protection intact

#### Scenario: Re-entering an endpoint on a branch's own ancestor chain is still a cycle

- **GIVEN** a cooperative host and a branch reached from a chain that itself
  called `direct:X` (an active ancestor hop)
- **WHEN** the branch re-enters `direct:X`
- **THEN** the call is rejected with the cycle error, and the guard's nesting
  depth limit counts ancestor and own-chain hops while ignoring sibling
  branches' hops (65 concurrent sibling hops are not a depth error)

#### Scenario: Cooperative visibility of BLOCK_SESSION cannot enable an invalid join

- **GIVEN** a transacted block session installed as `BLOCK_SESSION` and a
  parallel branch executing a SQL step on the SAME datasource inside the
  block, exercised at the runtime join layer
- **WHEN** the step is `Managed` with a baked join scope id that differs from
  the block session's scope id
- **THEN** under `Cooperative` (session visible) the step fails with
  `JoinScopeMismatch`, and under `Tasks` (session absent in the spawned
  branch) it fails with the fail-closed `JoinSessionMissing` admission error;
  in neither case does it join
- **WHEN** the step is `Managed` with no baked join scope
- **THEN** it is rejected with `ManagedOutsideBlock` in BOTH modes
- **WHEN** the step is `Auto` (no baked join scope)
- **THEN** it executes autonomously in both modes and never joins the block's
  transaction

#### Scenario: Parallel EIP inside a transacted block that joins no SQL step stays legal

- **GIVEN** a route whose transacted block contains a parallel split that
  reaches no joined SQL step
- **WHEN** the route is loaded under a cooperative host
- **THEN** the load succeeds with the same typed outcome as under a Tasks
  host, and every construct ADR-0101 rejects today is rejected with the same
  typed error as under a Tasks host

### Requirement: Branch mode installed at every pipeline entry

The system SHALL install the host-selected branch mode explicitly at every
pipeline entry and continuation — the route pipeline at registration, the
compiled route pipeline (explicit compilation, hot-reload swap, dry-run), the
aggregate-split pre and post pipelines, and the resequencer post-continuation —
by wrapping each compiled pipeline with a scope that re-installs the host
mode, INCLUDING the default mode, so that a default-mode pipeline never
inherits an incompatible mode from an enclosing execution context (for
example a default pipeline entered inline from inside a cooperative scope).
The installed mode SHALL be observable at run time by the parallel EIPs, and
each propagation site SHALL be pinned by a test that fails when that site's
wrapper is removed: registration, compilation, hot-reload swap, dry-run
pipeline, aggregate-split pre pipeline, aggregate-split post pipeline, and
resequencer continuation. Nested parallel EIPs (a split inside a multicast
branch) carry no wrapper of their own and SHALL be pinned by a separate test
asserting the nested EIP observes the enclosing host mode in both selections.
Detached tasks (wire-tap tap tasks, aggregator maintenance and timeout tasks,
resequencer driver and timer tasks, seda forwarders) SHALL remain unscoped:
they are not pipeline entries, and detached execution is a separate host
capability out of scope for this requirement. The default mode adds a
per-pipeline wrapper; the wrapper's overhead SHALL be measured on the same
host by running the same `pipeline_throughput` workload against the pipeline
with and without the wrapper (and against the unmodified baseline before the
change), and all measured numbers SHALL be recorded with this change — the
overhead is accepted for the sake of isolation and is not engineered away at
the cost of it.

#### Scenario: Default-mode pipeline entered inline from a cooperative scope stays default

- **GIVEN** a route whose pipeline was compiled under the default `Tasks`
  selection, invoked inline (direct-style) from inside a cooperative scope
- **WHEN** a parallel EIP inside that route reads the installed mode
- **THEN** it observes `Tasks`, not the enclosing `Cooperative`

#### Scenario: Each pipeline entry carries the host mode

- **GIVEN** a host selection of `Cooperative`
- **WHEN** the mode is read inside each of: the registered route pipeline, the
  explicitly compiled pipeline, the hot-reload-swapped pipeline, the dry-run
  pipeline, the aggregate-split pre pipeline, the aggregate-split post
  pipeline, and the resequencer post-continuation
- **THEN** every site observes `Cooperative`, and removing that site's
  propagation wrapper makes its test fail

#### Scenario: A nested parallel EIP observes the enclosing mode without its own wrapper

- **GIVEN** a host selection of `Cooperative` and, separately, of `Tasks`
- **WHEN** a split nested inside a multicast branch reads the installed mode
- **THEN** it observes the host selection in both cases with no nested
  propagation wrapper installed

#### Scenario: Wrapper overhead is measured and recorded

- **GIVEN** the `pipeline_throughput` workload run on the unmodified baseline,
  and the same workload run with and without the default-mode wrapper on the
  same host after the change
- **WHEN** the measured numbers are compared
- **THEN** all runs' numbers are recorded with this change and the default
  mode's per-exchange behaviour is otherwise unchanged from the native
  baseline
