# Proposal: sql-cancel-repool

## Why

Follow-up to the pool error/rollback work (rc-en1ud). Two windows reviewed as
residual risks remain where a connection holding an **open user transaction**
(or any unknown-statement state) is returned to the pool without a rollback,
because the blessed sql-pool contract scopes cancellation-safety to *cleanup in
flight* (`DiscardOnDrop` around the rollback attempt only):

1. **Cancellation between acquire and cleanup start** in `execute_modify` /
   `fetch_single_rows` (route timeout mid-statement): the single-mode pool
   paths (`run_select`, `run_modify`, `run_batch`) hold a plain
   `PoolConnection` from acquire until the statement run resolves. If the call
   future is cancelled while the statement is in flight, the guard does not
   exist yet, and the plain handle drops back into the pool with unknown state.
2. **Mid-stream consumer abandonment**: dropping a `StreamBody` mid-iteration
   cancels the `try_stream!` generator at an await point; the connection
   acquired inside the generator re-pools unrolled.

Both leak server-side session state (session GUCs, temp tables, held advisory
locks, an open transaction block) to the next borrower of the same pool slot.

## What Changes

- Extend the sql-pool cancellation-safety contract from "cleanup in flight" to
  **acquire-to-finish**: the `DiscardOnDrop` guard is armed from acquire,
  before any user statement can run, on every single-mode pool path
  (select, modify, batch, StreamList).
- A dropped `StreamBody` rolls back or discards: the stream path arms the same
  guard at its lazy acquire and disarms only on exhaustion or a decided error
  path.
- Evidence is **connection-level**: PostgreSQL fixtures observe leaked session
  state (session GUC, session temp table, held advisory lock, backend PID) on
  the next borrower of the same pool, not only internal counters.
- In scope: `crates/components/camel-sql` (producer guard arming), and
  `crates/camel-test/tests/sql_transacted_test.rs` (PG fixtures).
- Out of scope: the joined/session path (its checkout and drop guards already
  exist), batch transaction semantics (sqlx `Transaction` rollback-on-drop),
  pool-after-release hooks, new public API, new dependencies,
  `scripts/xtask/**` (owned by mission 637).

## Acceptance criteria

- The six prescribed fixtures exist and are deterministic (no sleeps, no
  `#[ignore]`, no retry loops): `cancel_between_acquire_and_cleanup_discards_the_connection`,
  `dropped_stream_body_does_not_re_pool_an_open_transaction`,
  `guard_is_armed_from_acquire`, `pool_connection_after_cancel_carries_no_session_state`,
  `committed_transaction_returns_a_reusable_connection`,
  `rolled_back_transaction_returns_a_reusable_connection`.
- The two window fixtures fail on today's code by observing the leaked session
  state on the next borrower, and pass after the guard arming.
- Happy-path reuse unchanged: a committed or rolled-back transaction returns
  its connection healthy and reusable (fixtures 5 and 6).
- Canonical sql-pool scenarios preserved verbatim; delta extends the
  cancellation-safety wording to acquire-to-finish.

## Risk budget

- The guard restructure is confined to four arming points in `producer.rs`
  (plus its docs); the borrowed execute fns and the session path are untouched.
- Risk accepted: a connection discarded on cancellation is closed, costing a
  reconnect — correctness over reuse in the unknown-state case.
- Rejected: pool after_release sweeps (bigger surface, redundant once the guard
  is armed from acquire).

Bd: rc-2ljv5
