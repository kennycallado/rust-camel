# Design: sql-cancel-repool

## Approach

The existing `DiscardOnDrop` guard (bd rc-en1ud) detaches a pooled connection
whose state is unknown. Today it is armed only inside `release_after_error`
(cleanup in flight). The change arms it **from acquire** on every single-mode
pool path, so any drop path — cancellation between acquire and cleanup start,
mid-stream abandonment, panic-free early return — detaches the connection
unless the run explicitly finished.

Arming points (all in `crates/components/camel-sql/src/producer.rs`):

1. `run_select` (non-stream), `run_modify`, `run_batch`: immediately after
   `acquire_connection` resolves, wrap the `PoolConnection` in
   `DiscardOnDrop`. On `Ok` the guard is disarmed and the connection re-pools
   unchanged. On `Err` the guard is disarmed into `release_after_error`, which
   re-arms its own guard for the rollback decision (keep/discard exactly as
   today).
2. `execute_stream_list`: inside the `try_stream!` generator, immediately
   after the lazy acquire. Disarm on exhaustion (healthy re-pool); on any
   failure path disarm into `release_after_error`; if the generator is
   dropped at an await point (consumer abandoned the `StreamBody`), the armed
   guard detaches the connection synchronously.

The joined/session path is untouched: `session.rs` already arms its checkout
and drop guards (R0 semantics). The batch `BatchTxMode::Own` transaction keeps
sqlx rollback-on-drop.

### PG evidence mechanism (connection-level, not counters)

Fixtures live in `crates/camel-test/tests/sql_transacted_test.rs` (the PG lane
target). Each window is reproduced **first** on today's code and must fail by
observing leaked session state on the next borrower of the same
`max_connections=1` pool:

- **Window 1** (`cancel_between_acquire_and_cleanup_discards_the_connection`):
  one `sql:` call runs `SELECT pg_catalog.pg_advisory_lock(638001) FROM
  (SELECT pg_catalog.set_config('camel.m638','armed',false)) s`. SQL
  evaluation order guarantees the FROM subquery (the session-GUC marker) runs
  before the target-list advisory lock blocks. The fixture holds lock 638001
  on a fence connection, waits until the server-side lock queue shows the
  waiter (bounded `wait_until`, annotated `allow-test-wait` — a server-truth
  barrier, not an assertion retry), then aborts the call task. The order is
  mandatory: abort the task, await its `JoinHandle` to a cancelled result,
  release the fence lock, and only then borrow again — on today's code the
  re-pooled zombie is still queued on the fence lock, so the next borrower's
  first exchange would otherwise wait on the fence instead of surfacing the
  leak. With the fence released first, the zombie completes its lock request
  and the next borrower observes it: today the marker is visible and the
  backend PID is unchanged; after the fix the connection was discarded
  (new backend, marker absent, the borrowed session holds no advisory lock on
  638001).
- **Window 2** (`dropped_stream_body_does_not_re_pool_an_open_transaction`):
  a StreamList statement `SELECT pg_catalog.set_config('camel.m638','stream',
  false) FROM generate_series(1, 100000)`; the fixture takes exactly one NDJSON
  chunk (the stream is ready — no barrier needed) and drops the `StreamBody`.
  Today the generator's connection re-pools with the session marker visible to
  the next borrower; after the fix the marker is absent and the backend PID
  changes.
- `pool_connection_after_cancel_carries_no_session_state`: a fixture-defined
  PL/pgSQL function unique to this fixture (`m638_probe_temp()`, dropped again
  in the fixture's DDL cleanup) creates a session temp table with a row; the
  dropped stream must leave no temp table for the next borrower (today: the
  table is visible; after: undefined-table `42P01` proves a fresh session).
- `guard_is_armed_from_acquire`: the complementary boundary — with the pool's
  sole slot held, the call future is polled once (a one-shot `poll_fn` probe)
  and must return `Pending`, deterministically parked at the acquire await
  (no spawn/abort race); dropping the parked future, releasing the slot, and
  borrowing again must complete within the acquire bound. No connection
  existed before the acquire resolved, so nothing can leak — the arming POINT
  (acquire, not cleanup) is pinned together with window 1, not alone.
- `committed_transaction_returns_a_reusable_connection` /
  `rolled_back_transaction_returns_a_reusable_connection`: session-tier
  `SqlTxSession` begin/commit and begin/rollback followed by a real `sql:`
  producer call on the same pool — the happy path is unchanged: the connection
  is reused (same backend on `max_connections=1`), the row visibility is
  correct, and no session state leaks. Additionally, the existing
  `execute_stream_list_materializes_ndjson` SQLite fixture gains a follow-up
  query on the same `max_connections=1` memory pool asserting the seeded
  `items` table is still visible — proving the post-guard exhaustion path
  re-pools the healthy connection instead of discarding it (a discarded
  connection would destroy the in-memory database).

Determinism: every wait is a bounded tokio timeout or the server-truth
`wait_until` barrier; no sleeps, no `#[ignore]`, no retry loops, no internal
counters (the connection-level observation is the proof).

## Affected crates

- `camel-component-sql`: guard arming at the four pool entry points in
  `producer.rs` + module docs. No public API change.
- `camel-test`: PG fixtures appended to `tests/sql_transacted_test.rs`.

## Architecture boundaries

Components layer only (`camel-component-sql` producer internals) and its
integration-test lane (`camel-test`). No `camel-api` ports, no DSL/Runtime
changes, no schema or bundle changes. The existing hexagonal boundary tests
continue to apply unchanged.

## Alternatives considered

- **Pool `after_release` sweep**: rejected — redundant once the guard is
  armed from acquire, and it widens the surface to every pool user.
- **Arm inside `execute_*_borrowed`**: rejected — those fns borrow the
  connection through `DbHandle`; ownership (and therefore the drop guard)
  belongs to the caller that acquires.
- **Route everything through `sqlx::Transaction`**: rejected — single mode is
  auto-commit by contract; explicit transactions belong to the session path,
  which is already guarded.
- **Internal discard counter as the test signal**: rejected — the order
  requires connection-level evidence; a counter may never be the sole proof.

Bd: rc-2ljv5
