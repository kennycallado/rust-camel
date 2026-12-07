# Proposal: recipient-panic-stop

## Why

`RecipientListService` parallel mode (bd rc-u1cak.2) violates its own fail-fast
contract. In the `JoinSet` drain loop (`crates/camel-processor/src/recipient_list.rs:97-121`),
an ordinary recipient error under `stop_on_exception=true` calls `abort_all()`
and returns immediately. A recipient **panic** arrives as a
`JoinError::is_panic()` result and only feeds `last_parallel_error` — the
ADR-0058 zero-success guard — so the remaining recipients keep running, may
complete, and the call can return `Ok` with a partial result. The fail-fast
flag is defeated by exactly the case it exists for.

Owner decision **OD-2 (2026-12-06)** approves the behaviour change: **a
panicking recipient is a failed recipient**. Under `stop_on_exception=true` a
panic triggers the same early termination as an error. This is an approved
BREAKING behaviour change (today a partial success is possible) and must be
documented per the compatibility policy (`fix(processor)!:` commit with
`BREAKING CHANGE:` footer, breaking notes in the docs pages that describe
`stop_on_exception`).

## What Changes

- **Code (minimal native change)**: map `JoinError::is_panic()` into the
  `stop_on_exception` arm of the parallel recipient drain loop — abort the
  outstanding recipients, return the panic error (`"recipient task panicked"`
  classification preserved), primary/first failure wins exactly as for errors.
  An explicit `is_panic` guard arm remains for the non-panic `JoinError`
  (cancellation by `abort_all`): a cancelled task is never reported as a panic.
- **Destructor safety pinned by analysis + test**: started recipients run in
  spawned tasks, so a panicking endpoint/future `Drop` is contained by the
  tokio task boundary — it can neither escape the coordinator nor launder the
  outcome to `Ok`. Main does NOT have the spike's bad shape (endpoint `Drop`
  outside `catch_unwind` in the coordinator); the test pins this.
- **Unchanged paths pinned by tests**: `stop_on_exception=false` (panic
  recorded as representative error, others continue, zero-success guard still
  fails an all-failed run); result ordering (completion order) unchanged on
  the success path.
- **Spec delta** against `segment-outcome-composition`: replace the
  recipient_list carve-out ("retains its own panic policy") with the approved
  rule and add scenarios for both `stop_on_exception` values.
- **Docs + compat**: breaking-change notes in
  `docs/src/yaml-dsl/step-verbs/routing.md` (`recipient_list` field table only)
  and `docs/src/eip/recipient-list.md`; `crates/camel-processor/CONTEXT.md`
  recipient_list row updated.

**Excluded (non-goals)**: `BranchConcurrency`/cooperative mode and the
in-task `catch_unwind` helper (C23, rc-41p3f.2); `multicast` and `split`
behaviour (both pinned); result ordering or aggregation semantics on the
success path; the sequential arm's code path (unchanged).

## Acceptance criteria

- Regression test that fails on main: parallel `[panics immediately,
  slow-and-ok]` with `stop_on_exception=true` returns `Err` naming the panic
  and the slow recipient is cancelled (drop-guard probe); on main it returns
  without the panic error and the slow recipient completes.
- `stop_on_exception=false`: panic recorded, others complete, all-panic run is
  an error (existing ADR-0058 tests unchanged).
- First failure wins when an ordinary error and a panic both occur.
- A recipient endpoint whose `Drop` panics does not escape the EIP call and
  does not launder the outcome to `Ok`.
- `camel-processor` component lane green; all existing result-ordering and
  zero-success tests unchanged.
- Spec delta states the behaviour change explicitly; compat impact classified
  as BREAKING with migration note (`stop_on_exception=false` restores the old
  behaviour); commit is `fix(processor)!:` with `BREAKING CHANGE:` footer;
  `cargo xtask changelog --check` passes.

## Risk budget

Error text changes only on the `stop_on_exception=true` panic path (new early
`Err("recipient task panicked: …")`). Routes that relied on survivors
completing after a panic must set `stop_on_exception=false` (the default) to
keep the old behaviour. No API changes; no new dependencies; success-path
ordering untouched.

Affected crates: `camel-processor`. bd: `rc-u1cak.2`.
