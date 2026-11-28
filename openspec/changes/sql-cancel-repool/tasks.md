# Tasks: sql-cancel-repool

All fixtures run with the environment from the mission order:
`CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target`,
`SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres`
(a host-network `postgres:16-alpine` container is already running).
The PG target is `crates/camel-test/tests/sql_transacted_test.rs`
(`#![cfg(feature = "integration-tests")]`); every fixture there uses
`boot_transacted_harness*`, `new_pool`, `acquire_conn` (bounded 5 s),
`run_ddl`, `scalar_i64`, `current_backend_pid`, and the one-shot
`poll_once_pending` helper that already exist in that file. Reuse them; do
not re-invent. Reproduce-first evidence (the failing run of tasks 1.1/1.2 on
today's code) is saved under `/home/shared/tmp/sql-cancel-repool/` and quoted
in the task report — the master conductor needs the before/after observation
in the park report.

## camel-test (PG fixtures)

### Task 1.1: Window-1 fixtures — cancel between acquire and cleanup start, and the arming-point boundary

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Steps:**
1. Add a small fixture helper `async fn auto_producer(h: &CamelTestContext, uri: &str) -> BoxProcessor` that builds the real single-mode (Auto) `sql:` producer exactly like `joined_producer` does (registry `get("sql")` → `create_endpoint(uri, &*ctx)` → `create_producer(support::test_rt(), &producer_ctx)`), but is documented for pool-path (Auto) calls — no block session installed, so `SqlProducer::call` takes the pool path. The `h.ctx().lock().await` inside carries `// allow-test-wait: harness ctx mutex test-owned and uncontended in-test` (same annotation as `joined_producer`, `sql_transacted_test.rs:1529`) — without it `lint-unbounded-wait` counts 2 findings against a ceiling of 0.
2. Add a lock-queue barrier helper `async fn advisory_waiter_waiting(observer: &AnyPool, key: i64) -> Result<bool, String>` returning `Ok(scalar_i64(observer, "SELECT count(*) FROM pg_catalog.pg_locks WHERE locktype='advisory' AND objid={key} AND granted=false") == 1)` (a session holds the lock, another session is queued on it). `pg_locks` is cluster-wide, so the observer MUST be an independent pool — the harness pool's sole connection is held by the parked call and a pool-level observe would self-deadlock (the Critical the plan review caught). Window 1 passes a dedicated `new_pool(url, 1, ACQUIRE)` observer (precedent: the P5 observer at `sql_transacted_test.rs:1720`); the fence connection itself is NOT used as observer.
3. Add fixture `cancel_between_acquire_and_cleanup_discards_the_connection` (`#[tokio::test(flavor = "multi_thread")]`):
   - Boot `boot_transacted_harness_with(HarnessPool { max_connections: 1, ..HarnessPool::DEFAULT })` → `(h, pool)` (no fixture table needed — the statement touches no user table).
   - Fence: a SEPARATE pool `new_pool(url, 1, ACQUIRE)` → `acquire_conn` → `SELECT pg_catalog.pg_advisory_lock(638001)` on that fence connection (session lock held). Observer: another SEPARATE `new_pool(url, 1, ACQUIRE)` for the lock-queue barrier.
   - Producer call on `auto_producer(h, "sql:SELECT pg_catalog.pg_advisory_lock(638001) FROM (SELECT pg_catalog.set_config('camel.m638', 'armed', false)) s?datasource=pg").await` — the FROM subquery (the session-GUC marker) is guaranteed to evaluate before the target-list advisory lock blocks.
   - Spawn the call as `tokio::spawn(async move { producer.oneshot(exchange()).await })`; `wait_until("window-1 statement parked on the fence lock", Duration::from_secs(10), Duration::from_millis(10), || async { advisory_waiter_waiting(&observer, 638001).await })` (poll interval per the P5 precedent `sql_transacted_test.rs:1769`; annotate `// allow-test-wait:` server-truth barrier — the call is provably inside the guard-armed window: past acquire, marker set, statement in flight). While asserting the barrier, capture `waiter_pid`: `sqlx::query_scalar::<_, i32>("SELECT pid FROM pg_catalog.pg_locks WHERE locktype='advisory' AND objid=638001 AND granted=false").fetch_one(&observer)` — the cancelled statement's true backend PID, observed BEFORE the cancellation.
   - `handle.abort()`; await the JoinHandle bounded: `tokio::time::timeout(Duration::from_secs(5), handle)` (precedent `sql_transacted_test.rs:914-917`; this also satisfies `lint-unbounded-wait`) and assert the JoinError reports cancellation; capture `size_at_cancel = pool.size()` IMMEDIATELY after (before any borrow — the discriminator: post-fix 0, today 1).
   - Release the fence: `SELECT pg_catalog.pg_advisory_unlock(638001)` on the fence connection, then drop it. (Order is mandatory — the re-pooled zombie is queued on the fence lock; releasing before borrowing lets today's zombie complete its request instead of deadlocking the borrower's ping.)
   - Borrower: `acquire_conn(&pool)` (bounded). OBSERVE FIRST, then assert, so the red run prints the leak instead of stopping at the first assert: capture on the borrowed connection (`&mut *conn`, P3 precedent `sql_transacted_test.rs:1508-1512`) `marker = sqlx::query_scalar("SELECT pg_catalog.current_setting('camel.m638', true)")`, `own_locks = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM pg_catalog.pg_locks WHERE locktype='advisory' AND objid=638001 AND granted AND pid=pg_backend_pid()").fetch_one(&mut *conn)`, and `borrower_pid = current_backend_pid(&pool)`-equivalent on the borrowed conn (`SELECT pg_backend_pid()`); print `waiter_pid`, `size_at_cancel`, `marker`, `own_locks`, `borrower_pid` (the before/after evidence), THEN assert: `size_at_cancel == 0` (post-fix; today 1), `marker == None` (today `Some("armed")` — the leak), `own_locks == 0`, and `borrower_pid != waiter_pid` (today equal — the zombie was re-served; post-fix the statement's backend is gone). This carries the spec's "different backend PID" observation as a direct assertion.
   - REPRODUCE-FIRST: with tasks 1.4's producer change NOT yet applied, run this fixture and save the failing output to `/home/shared/tmp/sql-cancel-repool/before-window1.txt` (quote the assertion failure or acquisition error in the task report).
4. Add fixture `guard_is_armed_from_acquire` (`#[tokio::test(flavor = "multi_thread")]`):
   - Boot the same harness (`max_connections: 1`).
   - `acquire_conn(&pool)` → `holder` (the pool's sole slot, provably taken).
   - `let producer = auto_producer(h, "sql:SELECT 1?datasource=pg").await;` — `let mut fut = Box::pin(producer.oneshot(exchange()))`; reuse the existing `poll_once_pending(&mut fut.as_mut())` helper (helper takes `&mut Pin<&mut F>`, precedent `sql_transacted_test.rs:1884`) — it MUST return true (parked at the acquire await, because the sole slot is held); panic if it completes.
   - Drop the parked future, drop the holder, then `acquire_conn(&pool)` (bounded) and run `run_sql(&pool, "SELECT 1")` — the pool is healthy: no connection existed before the acquire resolved, so nothing leaked; together with window 1 this pins the arming point (acquire, not cleanup).

**Tests:**
- `cancel_between_acquire_and_cleanup_discards_the_connection`: setup harness pool max=1 + fence connection holding advisory lock 638001 + dedicated observer pool → spawn the marker-setting blocking `sql:` call, `wait_until` the lock queue shows the waiter, abort, await the bounded-cancelled JoinHandle, capture `size_at_cancel`, release the fence → assert `size_at_cancel == 0`, next borrower's `current_setting('camel.m638', true)` is NULL and its session holds no granted advisory lock 638001. Command: `CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test cancel_between_acquire_and_cleanup_discards_the_connection`. Expected: FAIL on today's code (marker visible / pool.size()==1) — that failure is the before-evidence; PASS after task 1.4.
- `guard_is_armed_from_acquire`: setup harness pool max=1 + sole slot held by the fixture → poll the Auto call once (pending at acquire), drop the parked future, release the slot → `acquire_conn` + `SELECT 1` succeed within the 5 s bound. Command: same target, filter `guard_is_armed_from_acquire`. Expected: PASS on today's code and after task 1.4 (regression guard for the arming point).

**Acceptance:**
- Both fixtures compile and run under the exact command above against the live `SQLTRANS_PG_URL` PostgreSQL; no `std::thread::sleep`, no `tokio::time::sleep` in the new code (`cargo xtask lint-test-sleep` exits 0), no `#[ignore]`, no retry loops (the single `wait_until` server-truth barrier carries an `// allow-test-wait:` annotation); the bounded post-abort JoinHandle await and the annotated ctx-mutex/lock awaits keep `cargo xtask lint-unbounded-wait` exiting 0; `cargo clippy -p camel-test --features integration-tests --test sql_transacted_test -- -D warnings` exits 0.
- `before-window1.txt` exists with today's failure; the task report quotes the assertion that failed.
- `cargo fmt --check -p camel-test` exits 0.

- [x] 1.1

### Task 1.2: Window-2 fixtures — dropped StreamBody abandonment and the temp-table session-state proof

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Steps:**
1. Add a stream helper `take_first_chunk_and_drop(exchange: &mut Exchange)` that moves `exchange.input.body`, matches `Body::Stream(stream_body)`, takes the boxed generator out of `stream_body.stream.lock().await` (annotate the lock await `// allow-test-wait:` per `sql_transacted_test.rs:1038` — `lock` is a wait-class method for `lint-unbounded-wait`; `Option<BoxStream>`), then wraps `StreamExt::next()` in `tokio::time::timeout(Duration::from_secs(5), ..)` and ASSERTS the first item is `Ok` with non-empty bytes (an `Err` first chunk must not fall through silently), then drops the taken generator (cancelling the `try_stream!` generator mid-iteration). Panic on any other body variant.
2. Add fixture `dropped_stream_body_does_not_re_pool_an_open_transaction` (`#[tokio::test(flavor = "multi_thread")]`):
   - Harness `max_connections: 1`; `auto_producer(h, "sql:SELECT pg_catalog.set_config('camel.m638', 'stream', false) FROM generate_series(1, 100000)?datasource=pg&outputType=StreamList").await`; `producer.oneshot(exchange())` completes Ok (the stream is lazy — no connection borrowed yet); `take_first_chunk_and_drop` (the FROM subquery sets the session-GUC marker server-side on the first row fetch, before the first yield).
   - Capture `size_at_cancel = pool.size()` IMMEDIATELY after the generator drop (before any borrow — post-fix 0, today 1; sqlx removes a detached connection synchronously on drop).
   - Borrower: `acquire_conn(&pool)` bounded; OBSERVE FIRST on the borrowed connection (`&mut *conn`): capture `marker = sqlx::query_scalar("SELECT pg_catalog.current_setting('camel.m638', true)")`; print `size_at_cancel` and `marker` (before/after evidence), THEN assert `size_at_cancel == 0` and `marker == None` (today: `Some("stream")` — the leak).
   - REPRODUCE-FIRST: run on today's code and save the failing output to `/home/shared/tmp/sql-cancel-repool/before-window2.txt`.
3. Add fixture `pool_connection_after_cancel_carries_no_session_state` (`#[tokio::test(flavor = "multi_thread")]`):
   - Harness `max_connections: 1`; DDL: `DROP FUNCTION IF EXISTS m638_probe_temp(); CREATE FUNCTION m638_probe_temp() RETURNS int AS $$ BEGIN CREATE TEMP TABLE m638_probe_table (v int); INSERT INTO m638_probe_table VALUES (42); RETURN 1; END $$ LANGUAGE plpgsql;` (fixture-unique function and table; the `DROP FUNCTION` above is the cleanup).
   - `auto_producer(h, "sql:SELECT (SELECT m638_probe_temp()) FROM generate_series(1, 100000)?datasource=pg&outputType=StreamList").await` — the UNCORRELATED scalar subquery is an InitPlan, so the function runs EXACTLY ONCE; the per-row form `SELECT m638_probe_temp() FROM generate_series(...)` would call it per row, fail `42P07` on row 2 (temp table already exists), abort the implicit transaction, and today's on-release ping would close the connection — the fixture could never reproduce the leak (measured in the plan-bless probe). `producer.oneshot(exchange())`; take one chunk, drop; capture `size_at_cancel = pool.size()` before any borrow.
   - Borrower: `acquire_conn(&pool)` → OBSERVE FIRST: `leak_count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM m638_probe_table").fetch_one(&mut *conn)` on the BORROWED connection (not the pool — the pool-level executor would park on its own acquire; the result is captured, not unwrapped: today it is `Ok(1)` — the temp table leaked with the re-pooled session, captured for the evidence), THEN assert `size_at_cancel == 0` and that `leak_count` is the undefined-table `42P01` error (downcast `sqlx::Error::Database` and compare `code()`).

**Tests:**
- `dropped_stream_body_does_not_re_pool_an_open_transaction`: setup harness pool max=1, StreamList producer → one chunk consumed, generator dropped, `size_at_cancel` captured → next borrower sees `size_at_cancel == 0` and the marker NULL on the borrowed connection. Command: `CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test dropped_stream_body_does_not_re_pool_an_open_transaction`. Expected: FAIL on today's code (marker visible / size_at_cancel==1, borrower_pid==waiter_pid) — before-evidence; PASS after task 1.4.
- `pool_connection_after_cancel_carries_no_session_state`: setup harness pool max=1 + `m638_probe_temp()` function → StreamList call, one chunk, drop → borrower's count query errors `42P01`. Command: same target, filter `pool_connection_after_cancel_carries_no_session_state`. Expected: FAIL on today's code (count returns 1); PASS after task 1.4.

**Acceptance:**
- Both fixtures run green only after task 1.4; on today's code both fail with the documented leak observation; `before-window2.txt` exists.
- No sleeps / `#[ignore]` / retry loops in the new code; the `// allow-test-wait:` annotation on the generator-lock await keeps `cargo xtask lint-unbounded-wait` exiting 0; `cargo clippy -p camel-test --features integration-tests --test sql_transacted_test -- -D warnings` exits 0; `cargo fmt --check -p camel-test` exits 0.

- [x] 1.2

### Task 1.3: Happy-path pins — committed/rolled-back reuse and the exhausted-StreamList follow-up

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)
- `crates/components/camel-sql/src/producer.rs` (modified — the existing `#[cfg(test)]` stream test only)

**Steps:**
1. Add fixture `committed_transaction_returns_a_reusable_connection` (`#[tokio::test(flavor = "multi_thread")]`): harness `max_connections: 1`; DDL starts with `DROP TABLE IF EXISTS m638_hp_commit_rows CASCADE` then `CREATE TABLE m638_hp_commit_rows (id SERIAL PRIMARY KEY, note TEXT)` (fixture-unique — cargo test runs fixtures in parallel, so 1.3's two fixtures MUST NOT share a table, and the DROP prefix is required because the container persists and task 1.4's full-lane run executes these fixtures a second time); open `SqlTxSession::open_on_pool` (same pattern as `pg_p3_cancel_before_and_after_handoff`), `session.begin()`, `exec_statement_for_test("INSERT INTO m638_hp_commit_rows (note) VALUES ('committed')")`, `session.commit()` → assert `TransactionOutcome::Committed`; capture `current_backend_pid(&pool)` as `pid_before`; run the real Auto producer call `auto_producer(h, "sql:insert into m638_hp_commit_rows (note) values ('via-sql')?datasource=pg").await` via `oneshot(exchange())` — assert Ok; capture `current_backend_pid(&pool)` as `pid_after`; assert `pid_before == pid_after` (same backend — healthy reuse on max=1) and `scalar_i64` counts both rows (1 committed + 1 via-sql; the committed row is visible through the reused pool).
2. Add fixture `rolled_back_transaction_returns_a_reusable_connection` (`#[tokio::test(flavor = "multi_thread")]`): same shape on its own table, DDL starting with `DROP TABLE IF EXISTS m638_hp_rollback_rows CASCADE` — insert `'rolled'`, `session.rollback()` → assert `TransactionOutcome::RolledBack`; Auto producer call inserts `'via-sql2'` → Ok; assert `pid_before == pid_after`, `scalar_i64("SELECT count(*) FROM m638_hp_rollback_rows WHERE note = 'rolled'") == 0` (the rolled-back row is absent) and the `'via-sql2'` row is present.
3. Extend the existing `execute_stream_list_materializes_ndjson` test in `producer.rs`'s test module: after the NDJSON materialization assertions, run a follow-up `sqlx::query_scalar::<_, i64>("SELECT count(*) FROM items").fetch_one(&pool)` on the same SQLite memory pool and assert it equals the seeded item count — the exhausted stream re-pooled its connection (a wrongly discarded connection would destroy the in-memory database, failing the follow-up). No other change to that test.

**Tests:**
- `committed_transaction_returns_a_reusable_connection`: setup harness max=1 + committed session transaction → Auto `sql:` insert completes Ok, same backend PID, both rows visible. Command: `CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test committed_transaction_returns_a_reusable_connection`. Expected: PASS on today's code (happy path unchanged — regression guard).
- `rolled_back_transaction_returns_a_reusable_connection`: setup harness max=1 + rolled-back session transaction → Auto `sql:` insert Ok, same backend PID, rolled row absent, via-sql2 row present. Command: same target, filter `rolled_back_transaction_returns_a_reusable_connection`. Expected: PASS on today's code.
- `execute_stream_list_materializes_ndjson` (extended): existing setup (SQLite `max_connections=1` memory pool, seeded `items`) → drain the stream to exhaustion → follow-up count on `items` succeeds. Command: `CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target cargo test -p camel-component-sql execute_stream_list_materializes_ndjson`. Expected: PASS on today's code and after task 1.4.

**Acceptance:**
- All three tests pass under the exact commands above.
- `cargo fmt --check -p camel-test -p camel-component-sql` exits 0; `cargo clippy -p camel-component-sql --all-targets -- -D warnings` exits 0; `cargo clippy -p camel-test --features integration-tests --test sql_transacted_test -- -D warnings` exits 0 (no unused bindings — every captured value is asserted or printed).

- [x] 1.3

## camel-component-sql (implementation)

### Task 1.4: Arm the discard guard from acquire on every single-mode pool path

**Files:**
- `crates/components/camel-sql/src/producer.rs` (modified)

**Steps:**
1. `run_select` (non-StreamList branch), `run_modify`, `run_batch`: immediately after `acquire_connection(pool).await?`, wrap the connection: `let mut guard = DiscardOnDrop(Some(conn));` (armed from acquire, before any user statement). Replace the `DbHandle::new(&mut conn)` borrow with `DbHandle::new(guard.conn_mut())`. On `Ok(())` disarm: `drop(guard.disarm())` — the connection re-pools exactly as today (requirement: happy path unchanged). On `Err(original)` hand the decided path the connection: `Err(release_after_error(guard.disarm(), original).await)` — `release_after_error` re-arms its own guard for the rollback decision (keep/discard unchanged).
2. `execute_stream_list`: inside the `async_stream::try_stream!` block, immediately after the lazy `pool_clone.acquire()`, wrap the connection in `DiscardOnDrop`. Route every use through `guard.conn_mut()` (the `plan_binds` call and the `q.fetch(&mut **guard.conn_mut())` row cursor). On the two early error paths (plan failure, bind failure) disarm into the existing `release_after_error(guard.disarm(), original)` calls. On the trailing failure path (`failure` set after the loop, after `drop(rows)`) the same. On exhaustion with no failure: `drop(guard.disarm())` before the generator ends — healthy re-pool unchanged. A consumer dropping the `StreamBody` mid-iteration drops the generator at an await point with the guard armed, which detaches the connection synchronously.
3. Update the module doc comment at the top of `producer.rs` (and the `DiscardOnDrop` struct doc) to state the new contract: the guard is armed from the acquire site on every single-mode pool path (select / modify / batch / StreamList), disarmed only on explicit finish (completed run or decided cleanup), so cancellation between acquire and cleanup start and mid-stream abandonment detach the connection.
4. Do NOT touch: `session.rs` (its own checkout/drop guards already cover the joined path), `execute_*_borrowed` signatures, `release_after_error` logic, batch `BatchTxMode` semantics, `scripts/xtask/**` (owned by mission 637), any public API.

**Tests:**
- `cancel_between_acquire_and_cleanup_discards_the_connection`, `dropped_stream_body_does_not_re_pool_an_open_transaction`, `pool_connection_after_cancel_carries_no_session_state` (from tasks 1.1/1.2): command `CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test` (full PG target). Expected: all PASS after this task (they failed before it).
- `guard_is_armed_from_acquire`, `committed_transaction_returns_a_reusable_connection`, `rolled_back_transaction_returns_a_reusable_connection`, `execute_stream_list_materializes_ndjson`: same commands as tasks 1.1–1.3. Expected: still PASS.
- Existing regression surface: `CARGO_TARGET_DIR=/home/shared/tmp/sql-cancel-repool/target cargo test -p camel-component-sql` (the SQLite suite incl. `failing_manual_begin_does_not_poison_the_pool`, the rollback-failure and cleanup-cancellation pins). Expected: all PASS — error-path keep/discard behavior unchanged.

**Acceptance:**
- The full PG lane and the camel-component-sql suite pass under the commands above.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-sql --all-targets -- -D warnings` exits 0; `cargo xtask lint-unwrap` exits 0 (no new unwrap).
- No change outside `producer.rs` in this crate; `git diff --stat` confirms.

- [x] 1.4
