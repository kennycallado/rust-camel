# sql-pool Specification

## Purpose
SQL pool behavior. The test suite verifies that `SqlPoolFactory::close`
completes only after the pool has no remaining connections, and covers the
SQLite memory URL classifier with a truth table.
## Requirements
### Requirement: SQL pool close drain is unit-tested

The SQL component test suite SHALL verify that the `SqlPoolFactory::close` seam completes successfully only after the created pool has no remaining connections.

#### Scenario: Close drains a released SQLite memory pool

- **GIVEN** a uniquely named SQLite shared-memory pool created by `SqlPoolFactory` and exercised with released pooled connections
- **WHEN** the test calls `SqlPoolFactory::close` through a `DatasourceHandle`
- **THEN** close returns successfully, the pool reports `is_closed()`, and `pool.size()` is zero without wall-clock waiting or infrastructure

### Requirement: SQLite memory URL classification has a truth table

The SQL component test suite SHALL cover the memory URL classifier with supported forms, case variants, and non-memory near misses.

#### Scenario: Classifier distinguishes memory and non-memory URLs

- **GIVEN** table rows containing bare SQLite memory URLs, named shared-cache `mode=memory` URLs, uppercase scheme/query variants, ordinary SQLite paths, a `memory.db` filename, and a non-SQLite URL with a memory query
- **WHEN** the classifier is evaluated for each row
- **THEN** each result matches its expected boolean, including uppercase memory forms and rejection of near misses

### Requirement: A failed single-mode statement never returns an open-transaction connection to the pool

The SQL producer SHALL roll back on the same pooled connection after any
single-mode statement error before that connection is released to the pool,
SHALL preserve the original statement error unchanged, and SHALL fail closed:
a successful rollback SHALL return the connection to the pool; benign
classification of a rollback ERROR is reserved for a database error whose
message is exactly SQLite's `cannot rollback - no transaction is active`, and
ANY other rollback error SHALL cause the connection to be discarded (detached
from the pool and closed). A benign rollback error SHALL be treated as
expected: the connection is kept for reuse. While cleanup is in flight, an
abrupt cancellation of the cleanup MUST also discard the connection rather
than return it to the pool. The cancellation-safety window extends from
cleanup in flight to ACQUIRE-TO-FINISH: on every single-mode pool path
(select, modify, batch, StreamList) the discard guard SHALL be armed from the
instant the pooled connection is acquired, before any user statement can run,
so that any drop path — a statement cancelled mid-flight, an early return, or
an unwind — discards the connection unless the run explicitly finished (a
completed statement or batch, or a decided cleanup: rollback succeeded or
benignly kept) or the drop happened before the acquire resolved. A discarded connection MUST NOT hand its session state (open
transaction, session GUC, session temp table, advisory lock, buffered
protocol state) to the next borrower; PostgreSQL fixtures SHALL prove the
absence of leaked session state on the next borrower of the same pool.

#### Scenario: Failing manual BEGIN does not poison the pool

- **GIVEN** a SQLite pool with `max_connections=1` and a seeded items table
- **WHEN** one single-mode modify call runs `BEGIN IMMEDIATE; INSERT INTO items (id,name) VALUES (9,'x'); INSERT INTO items (id,name) VALUES (9,'y'); COMMIT;` and fails mid-transaction
- **THEN** the call returns Err, and a following call on the same pool completes within a 2-second bound with row 9 absent (the abandoned transaction was rolled back)

#### Scenario: Rollback failure discards the connection

- **GIVEN** a failed single-mode statement has left an open transaction on the acquired connection
- **WHEN** the rollback attempt on that connection fails with any error other than SQLite's benign "no transaction is active" result
- **THEN** the connection is detached from the pool and closed instead of being returned for reuse (fail closed), and the original statement error is preserved

#### Scenario: Cancellation during cleanup discards the connection

- **GIVEN** cleanup (the rollback attempt) has started on the connection after a statement failure
- **WHEN** the cleanup future is cancelled before the rollback resolves
- **THEN** the connection is discarded instead of being returned to the pool with unknown state

#### Scenario: Ordinary failure keeps its message and the pool usable

- **GIVEN** a plain failing statement with no manual BEGIN
- **WHEN** the statement fails
- **THEN** the original error message is preserved unchanged and the next call on the same pool succeeds

#### Scenario: Cancellation between acquire and cleanup start discards the connection

- **GIVEN** a single-mode `sql:` call whose statement has set a session-scoped marker and is deterministically blocked on an advisory lock held by a fence connection (fixture `cancel_between_acquire_and_cleanup_discards_the_connection`)
- **WHEN** the call future is cancelled while the statement is in flight
- **THEN** the connection is discarded: the next borrower of the same `max_connections=1` pool observes a different backend PID, the session marker absent, and the borrowed session (`pg_backend_pid()`) holds no advisory lock on 638001 — none of the cancelled statement's session state

#### Scenario: The discard guard is armed from acquire

- **GIVEN** the pool's sole slot is held so a `sql:` call polled once is deterministically parked `Pending` at the acquire await (fixture `guard_is_armed_from_acquire`)
- **WHEN** the parked call future is dropped before the acquire resolves, the slot holder releases, and the next call runs on the same pool
- **THEN** no connection existed or leaked before the acquire resolved and the next call completes within the acquire bound — pinning the arming point together with the window-1 scenario, not alone

#### Scenario: A pool connection after a cancelled statement carries no session state

- **GIVEN** a StreamList `sql:` call whose statement created a session temp table with a row through a fixture-unique PL/pgSQL function before the consumer drops the `StreamBody` mid-iteration (fixture `pool_connection_after_cancel_carries_no_session_state`; the function is dropped again in the fixture's DDL cleanup)
- **WHEN** the next connection is borrowed from the same pool
- **THEN** the temp table is absent from that session (undefined-table `42P01`), proving the cancelled connection did not re-pool its session state

#### Scenario: A committed transaction returns a reusable connection

- **GIVEN** a session transaction that commits (fixture `committed_transaction_returns_a_reusable_connection`)
- **WHEN** a real single-mode `sql:` call runs on the same pool afterwards
- **THEN** the call completes within the acquire bound, the committed row is visible, and the pool reuses the same backend on `max_connections=1`

#### Scenario: A rolled-back transaction returns a reusable connection

- **GIVEN** a session transaction that rolls back (fixture `rolled_back_transaction_returns_a_reusable_connection`)
- **WHEN** a real single-mode `sql:` call runs on the same pool afterwards
- **THEN** the call completes within the acquire bound, the rolled-back row is absent, and the pool reuses the same backend on `max_connections=1`

### Requirement: Mid-stream abandonment never re-pools the stream's pooled connection

The StreamList path acquires its pooled connection lazily when the exchange
body is drained. The stream SHALL arm the discard guard from that acquire,
SHALL disarm it only when the stream is exhausted (healthy re-pool) or its
error path has decided (rollback keep/discard), and SHALL discard the
connection when the consumer abandons the `StreamBody` mid-iteration and the
`try_stream!` generator is cancelled at an await point. A dropped `StreamBody`
MUST never leave an open transaction or unknown protocol state on a pooled
connection — "open transaction" meaning the implicit transaction of the
statement's unfinished portal — and PostgreSQL fixtures SHALL observe the
leaked or absent session state (session GUC marker, backend PID) on the next
borrower of the same pool.

#### Scenario: Dropped StreamBody does not re-pool an open transaction

- **GIVEN** a StreamList `sql:` call whose statement sets a session-scoped marker before streaming rows (fixture `dropped_stream_body_does_not_re_pool_an_open_transaction`)
- **WHEN** the consumer takes exactly one streamed chunk and drops the `StreamBody`
- **THEN** the stream's connection is discarded: the next borrower of the same `max_connections=1` pool observes the session marker absent and a different backend PID

#### Scenario: An exhausted StreamList returns its connection healthy

- **GIVEN** a StreamList `sql:` call whose stream is drained to completion (fixture `execute_stream_list_materializes_ndjson`)
- **WHEN** the consumer drains the stream to exhaustion
- **THEN** every streamed chunk is produced and the connection re-pools healthy for reuse — the fixture's follow-up query on the same `max_connections=1` SQLite memory pool still sees the seeded `items` table (a wrongly discarded connection would have destroyed the in-memory database)

