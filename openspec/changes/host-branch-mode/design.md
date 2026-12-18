# Design: host-branch-mode

## Approach

Portability epic `rc-41p3f` (C23), sibling of the landed clock seam (729).
Parallel EIPs (`split`, `multicast`, `recipient_list`) always spawn Tokio tasks;
they panic with no runtime and lose task-locals at every spawn. The host gets an
explicit, never-inferred branch execution mode, carried to the EIPs as a
task-local installed by a wrapper on every compiled pipeline. Design authority:
bd `rc-41p3f.2` + spike p3 (`56d653983`, `eecc97b52`, `beb2fbba9`); spike names
are references, not API decisions.

### API decisions (spike names kept deliberately)

- `camel_api::branch_concurrency::BranchConcurrency { Tasks (default),
  Cooperative }`, `#[non_exhaustive]`, private task-local `MODE`, `current()`,
  `scope(mode, fut)`. Names kept: the bd ticket and report use exactly this
  vocabulary; renaming adds churn without clarity.
- `camel-processor::branch_set::BranchSet<T>` (pub(crate)): `JoinSet` under
  Tasks, `FuturesUnordered<Box<dyn Future + Send>>` under Cooperative;
  `new() -> Result<Self, CamelError>`; `spawn`/`join_next`/`abort_all`.
- Tasks without a runtime: `CamelError::ProcessorError` naming
  `BranchConcurrency::Tasks` (existing typed variant, message names the mode —
  a new error variant would ripple every match site for no gain).
- Cooperative panic containment: split/multicast already wrap each branch body
  in `catch_unwind` inside the branch future (B1 semantics, works in both
  modes); recipient_list's cooperative panic containment is provided by
  `GuardedBranch`'s poll catch (Tasks keeps its native `JoinError::is_panic`
  mapping — OD-2 semantics unchanged; no recipient-call helper — the round-1
  plan-bless moved containment entirely into the branch-set boundary).

### Host selection (independent setting, not the profile)

`ExecutionProfile` (spike's selection surface) is part of deferred D and is not
on main. The mode is a separate host setting:

- `camel-core::CamelContextBuilder::branch_concurrency(BranchConcurrency)`
  (fluent setter, pattern of `host_profile`, context_builder.rs:121-125; the
  spike's `with_` prefix is deliberately dropped — the actual precedent setter
  has no `with_`).
- `DefaultRouteController` stores it (field + `pub(crate)` setter, precedent
  `set_host_profile` route_controller.rs:310); `route_compiler_ext` reads it.
- The camel-api `RouteController` trait is untouched.

### Isolation: scope installed at EVERY pipeline entry, default included

p3 wrapped only non-default pipelines, so a default pipeline entered inline
(direct:) from a cooperative scope inherited Cooperative. Owner ruling: isolation
outranks overhead. The wrapper (`BranchModeScope`, a tower `Service` that
`branch_concurrency::scope(mode, inner.call(exchange))`s) is applied
UNCONDITIONALLY with the host mode — default `Tasks` pipelines are wrapped too,
so every pipeline entry re-installs its own mode and never inherits an
incompatible ambient one. Equivalent alternatives considered (mode threaded
explicitly through the pipeline chain; per-exchange field on `Exchange`):
rejected — they touch every processor signature or leak into the exchange
contract; the task-local wrapper is the spike-proven mechanism.

Placement rule: one wrapper per compiled pipeline object, at the compile/
registration boundary where the pipeline is finalized (no double wrap — nesting
same-mode scopes is harmless but doubles overhead the benchmark must pay for):

1. route pipeline at registration (`build_managed_route` finalization,
   route_controller.rs:816)
2. `compile_route_impl` output (route_compiler_ext.rs:737) — explicit
   compilation, hot-reload recompile, dry-run compile
3. aggregate-split pre (:556) and post (:568) pipelines
4. resequencer post-continuation (:620)

Each of these seven entries is pinned by a removal test (the test fails when
that site's wrapper is removed). Nested parallel EIPs carry no wrapper of
their own: they are pinned by a separate observation test asserting the
nested EIP observes the enclosing host mode in both selections (a spawned
branch exists only under a `Tasks` ambient mode and reads the default
`Tasks`; the cooperative case never spawns, so inheritance covers it).

Detached tasks stay unwrapped by design (p3, report §5): wiretap tap tasks
(wire_tap.rs:305/:334), aggregator maintenance/timeout tasks (aggregator.rs
:692/:1191), resequencer actor/gap/batch timers (resequencer/mod.rs:214,
stream.rs:205, batch.rs:299), seda forwarders, consumer-management watchers.
They need `DetachedTasks`, which C23 does not provide; documented in the spec.

### Design-time probe (run once, conclusion recorded)

`tokio::task_local!` semantics without a runtime, probed in this worktree
(3/3 green): `scope()` + `try_with` work under `futures::executor::block_on`
with no Tokio runtime; a `tokio::task::spawn`ed task does NOT inherit the
scoped value; branches polled through `FuturesUnordered` inside the scope DO
see it. The mechanism is viable exactly as the spike reported.

### Spec-bless round 2 findings (applied)

- **Lineage-aware cleanup (High).** `InlineGuard::Drop` retains by name
  (inline_guard.rs:40-48); with lineages, that would erase a sibling's hop of
  the same name. Fix: the guard stores its full hop identity (name + lineage
  at enter time) and Drop removes exactly that identity — never anything
  derived from the ambient lineage at drop. Child identities are distinct per
  fork; depth counts active ancestor-and-own-chain hops (prefix-or-equal of
  the caller's lineage), ignoring siblings. Scenarios split: sibling-success
  (incl. "dropping one sibling leaves the other's protection intact") and
  ancestor-rejection are separate.
- **Drop-guard panic boundaries (High).** A Drop-only guard cannot catch a
  destructor panic fired when the inner future's state is destroyed at
  `Ready` inside the poll, nor can a caught payload be dropped safely. Fix:
  the branch-failure boundary covers BOTH paths — premature disposal (Option::
  take the pinned box, drop under catch_unwind) and polling (poll under
  catch_unwind; a panic out of poll is caught, its payload forgotten, and
  surfaced through the same branch-failure shape the Tasks arm produces).
  Split/multicast map it to a Failed outcome with the branch index;
  recipient list to the panicking-recipient error. Tests separate
  recipient-list fail-fast (returns the ORIGINAL error) from run-future drop
  (no result, no escape); split has no fail-fast, so its disposal test is the
  run-future drop. Tasks' native mapping untouched.
- **SQL scenario inputs (Medium).** Scenario now names the inputs: same-
  datasource Managed step with mismatched baked scope → `JoinScopeMismatch`
  (Cooperative) / `JoinSessionMissing` (Tasks); Managed without baked scope →
  `ManagedOutsideBlock` in both; Auto → autonomous in both.
- **Non-yielding-poll assumption (Medium).** Scenario asserts no sibling is
  polled DURING the non-yielding poll (polls before/after permitted) — no
  start-order assumption.
- **design.md Phase 2 wording (Medium).** Removal-fail list limited to the
  seven entry wrappers; nested split-in-multicast is a separate observation
  test in both selections.

### Spec-bless round 1 findings (applied)

- **Inline guard false cycles (High).** `enter()` rejects a name anywhere on the
  shared stack (camel-direct/inline_guard.rs:57-61), so overlapping cooperative
  siblings calling the same `direct:` endpoint false-positive as cycles.
  Fix: branch-chain lineage. `camel-api::branch_concurrency` gains a lineage
  task-local; `BranchSet`'s cooperative arm installs a child lineage per branch;
  the guard stamps each active hop with the pushing lineage and rejects only a
  name match whose lineage is a prefix of (or equal to) the caller's — ancestors
  are prefixes (still cycle errors), siblings diverge (succeed). Depth counts
  hops per lineage (65 concurrent sibling hops are not a depth error). Tasks and
  the no-branch path are behaviour-identical (fresh task = root lineage = every
  hop is a prefix, as today). `camel-direct` is touched for the guard; it gains
  an AGENTS.md COMPONENT LANES row.
- **Disposal-time panics (High).** Dropping pending cooperative branches (fail-
  fast `abort_all`/`clear`, or drop of the run future) runs their destructors on
  the caller's task; a panicking destructor would escape and replace the primary
  failure (Tasks contains it inside the aborted task, join loop ignores it).
  Fix: `BranchSet`'s cooperative arm wraps each pushed future in a drop guard
  (`ManuallyDrop` + `catch_unwind` in `Drop`; the branch is `Pin<Box<dyn Future
  + Send>>`, so moving the box in `Drop` is sound) — destructor panics are
  contained, no `unsafe Send/Sync` impls, primary failure preserved.
- **SQL scenario outcomes (High).** Scenario split per exact outcome: baked
  scope differing + Cooperative → scope-mismatch error (session visible);
  baked scope differing + Tasks → session absent → fail-closed admission error;
  no baked scope → Auto executes autonomously, Managed rejected outside a
  block; no case joins a transaction its scope does not own.
- **Scheduling guarantees (Medium).** Concurrency proof uses a rendezvous
  releasing only when all N branches started (`parallel_limit` admits all,
  bounded give-up — a sequential run fails the rendezvous instead of
  deadlocking, no sleeps). CPU parallelism asserts only the cooperative
  constraint (no sibling poll during a non-yielding poll). Stop gate scoped to
  split/multicast; recipient-list fail-fast stated separately.
- **Nested EIPs (Medium).** Nested split-in-multicast has no wrapper of its
  own; it is pinned by a separate observation test. Self-consistency argument:
  a spawned branch exists only under a `Tasks` ambient mode, and a spawned
  branch reads the default `Tasks` — the mode can never be observed wrongly at
  a nested EIP; the enclosing pipeline wrapper covers the cooperative case.
- **Benchmark (Medium).** `pipeline_throughput` calls `compose_pipeline`
  directly and bypasses the wrapper; the measurement is the same workload with
  and without the actual wrapper on the same host, plus the unmodified
  baseline (already saved as criterion `main-baseline`).

### Task-local inheritance contract (documented, tested)

camel-processor reads no task-locals itself; the difference manifests inside
camel-core (`run_steps` cancel checks, route_compiler.rs:609-613) and the sql
producer's BLOCK_SESSION admission (camel-sql/producer.rs:1094):

| Task-local | Tasks (spawned) | Cooperative |
|---|---|---|
| `CANCEL_TOKEN` (route_compiler.rs:52) | not inherited (check skipped — status quo) | inherited (checks run) |
| `DISPATCH_CANCEL` (route_compiler.rs:59) | not inherited | inherited |
| `BLOCK_SESSION` (camel-api/transaction/join.rs:39) | not inherited (fail-closed admission) | inherited |
| `INLINE_STACK` direct inline guard (camel-direct/inline_guard.rs:21) | not inherited | inherited (ancestor hops via branch-chain lineage, never sibling mutations) |

Cooperative visibility of `BLOCK_SESSION` cannot enable an invalid join: a SQL
step joins only when its own baked `JoinScope` id equals
`BLOCK_SESSION.scope()` (ADR-0101 runtime model); a scopeless SQL step in a
cooperative branch fails join admission exactly as spawned ones do. ADR-0101's
LEXICAL load rejections are untouched — no blanket prohibition; a parallel EIP
in a transacted block reaching no joined SQL step stays legal in both modes.

## Affected crates

- `camel-api`: `branch_concurrency` module (vocabulary, task-local, branch
  chain lineage for the inline guard, tests); root re-export.
- `camel-processor`: `branch_set` module (mode dispatch, disposal + poll-path
  drop/poll guard, cooperative lineage boundary); split/multicast/recipient_list
  run branches through `BranchSet` (cooperative panic containment lives in
  `GuardedBranch`'s poll catch — no recipient-call helper); contract tests
  `tests/cooperative_branches.rs` (rewritten from p3 on top of B1/B2 semantics).
- `camel-core`: host setting (builder + controller), `BranchModeScope`
  (pub(crate), lifecycle/adapters), unconditional wrap at the four placement
  sites, propagation tests, ADR-0101 interaction tests, benchmark A/B.
- `camel-component-direct`: inline guard lineage awareness (per-hop lineage
  stamp, prefix cycle check, per-chain depth count); COMPONENT LANES row.

## Architecture boundaries

Runtime/DSL/Components/Languages/Functions untouched: no new edges (all three
crates already depend on camel-api; `futures` and `tokio` are existing deps).
Mode plumbing lives in `lifecycle/adapters` — never in `lifecycle/domain` or
ports (hexagonal test rules :162/:317/:707). No project-authored
`unsafe Send/Sync` (`lint-unsafe-safety`); Send/Sync contracts preserved
(`BranchSet<T: Send + 'static>`; `join_next` surfaces the same failure
BEHAVIOUR in both modes — Tokio cannot construct a `JoinError` for a
cooperative branch, so the failure shape is normalized at the branch-set
boundary, not by sharing the internal type). No second engine, no runtime
abstraction, no `Clock`-trait analog.

## Phases

### Phase 1 — processor/api: mode, BranchSet, contract tests

Self-contained in camel-api + camel-processor + camel-direct (guard lineage
only); core untouched. Vocabulary module incl. branch-chain lineage (+ 
re-export), `BranchSet` (mode dispatch, disposal drop guard, cooperative
lineage boundary), the three EIPs wired through it, inline-guard lineage
awareness, `tests/cooperative_branches.rs` pinning in BOTH modes: ordering,
overlap, `parallel_limit` bound + saturation, early termination (Stop gate for
split/multicast, first-observed-error fail-fast for recipient list), panic
containment incl. disposal-time destructor panics, cancellation/drop,
task-local inheritance matrix, inline-guard ancestor/sibling semantics (the
sibling-success regression overlaps the direct: calls at guard admission —
the inline dispatcher still serializes consumer execution; the guard hops are
what overlap),
nested parallel EIPs, Tasks-without-runtime typed error, cooperative
rendezvous concurrency (never sequential), no sibling poll during a
non-yielding poll. Exit: `cargo test -p camel-api`, `cargo test
-p camel-processor`, `cargo test -p camel-component-direct` green.

### Phase 2 — core: host setting, propagation, ADR-0101 interaction, benchmark

Host setting (builder + controller), `BranchModeScope`, unconditional wrap at
the four sites, propagation removal tests for the seven entry wrappers
(registration, compilation, hot-reload swap, dry-run, aggregate-split pre AND
post, resequencer continuation — the aggregate-split pre pipeline and the
resequencer continuation have no dedicated test today and gain one) plus the
separate nested split-in-multicast observation test in both host selections
(no nested wrapper exists to remove), ADR-0101 interaction tests (loader
rejections identical under a cooperative host; parallel EIP legal in a
non-joining block in both modes; cooperative BLOCK_SESSION join-safety 5c/5d;
Tasks invisibility 5e; default isolation 5f), `pipeline_throughput` bench
before/after with the wrapper installed (baseline saved as criterion
`main-baseline`: steps/1 391 ns,
steps/5 1.062 µs, steps/20 3.609 µs median), spec delta realized. Exit:
`cargo test -p camel-core` + hexagonal suite green, bench numbers recorded,
`openspec validate` clean.
