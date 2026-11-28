//! PG runtime fixtures for the transacted-block probes P1–P6
//! (`sqltrans-exec` step 8).
//!
//! Probes were observed against PostgreSQL 16.10-alpine with sqlx 0.9.0
//! (`/home/shared/tmp/sqltrans-exec-verify/probe-digest.md`). These fixtures
//! turn them into the frozen names from
//! `openspec/changes/sqltrans/specs/sql-transactions/spec.md`:
//!
//! - [`transacted_commit_deferred_fk`] — P1: a `DEFERRABLE INITIALLY
//!   DEFERRED` FK violation surfaces at COMMIT as `23503` and maps to the
//!   typed `CommitFailed`; no row persists; the pool stays usable.
//!   [`transacted_commit_rejected`] is the spec's alias for the same flow.
//! - [`transacted_backend_kill_commit_uncertain`] — P2:
//!   `pg_terminate_backend` from a deferred constraint trigger kills the
//!   backend inside COMMIT (`FATAL 57P01`) → `CommitUncertain`, no rollback
//!   claim, and the pool serves a NEW backend afterwards (the spec's
//!   Docker-suite backend-termination fixture).
//! - [`transacted_cancel_before_commit`] — P3a: cancellation before the
//!   driver handoff → bounded (`< 5 s` grace) rollback, no write persists.
//!   The cancellation-TIMING scenarios
//!   (`transacted_cancel_after_commit_ack` / `transacted_cancel_after_commit_lost`)
//!   are segment-tier fixtures in `camel-core::transacted_segment` —
//!   CANCEL_TOKEN is a camel-core crate-private task-local, so the timing
//!   cannot be installed from this suite.
//! - [`transacted_commit_ack_stray_rollback_noop`] — P3b: after an
//!   acknowledged COMMIT a stray `ROLLBACK` is a server-side no-op and the
//!   committed row survives.
//! - [`transacted_prior_borrower_discard`] — P4: `max_connections=1`
//!   abandoned transaction; the admission hygiene ROLLBACK discards it, the
//!   same backend PID proves no replacement can satisfy the assertion, and
//!   the naive-`BEGIN` poisoning hazard is pinned as the regression that
//!   justifies mandatory hygiene.
//! - [`transacted_pool_exhausted_typed`] — P5: a held `max_connections=1`
//!   slot + the acquire bound yields the typed `PoolExhausted` naming
//!   datasource, `max_connections`, and `waited_ms`.
//! - [`transacted_busy_slot_deterministic`] — P6: a statement holding the
//!   session's single execution slot makes a concurrent admission return the
//!   typed `Busy` without awaiting.
//!
//! Path realism: step 9 registered `SqlTransactionManager` per catalog
//! datasource, so the fixtures
//! drive the real `SqlTxSession` through a test-only [`TransactionManager`]
//! and `TransactedSegment`; the block body joins through the real
//! `BLOCK_SESSION` task-local and executes on the session's connection (the
//! lent-connection stand-in for the joined `sql:` step). Session-level
//! `SQLTRANS_PG_URL` (§ below) keeps the CI-owned testcontainers path for the
//! rest of the suite untouched.
//!
//! Database selection: when `SQLTRANS_PG_URL` is set the fixtures use that
//! URL (locally a `--network host` PostgreSQL container, because this host's
//! mapped-container-port data leg is dead); otherwise they start the shared
//! testcontainers PostgreSQL exactly like `sql_test.rs`. Each fixture's body
//! is identical on both paths.
//!
//! Route tier: [`route_transacted_block_commits`] drives a real
//! `transacted("pg", [ .. ])` route through [`CamelTestContext`], with the
//! suite's pool served by a boot-shaped catalog and one
//! [`SqlTransactionManager`] registered per datasource. The task-2.3 fixtures
//! around it prove the rest of the route-tier contract:
//! [`route_transacted_block_rolls_back_all_steps`] (a failing second joined
//! step reverts the first), [`route_transacted_block_commit_uncertain_is_fatal`]
//! (the P2 kill surfaces through the route error surface),
//! [`route_transacted_block_bakes_join_scope`] (lexical baking: the block and
//! its sequential-split fragment share one transaction while a `direct:`
//! callee writes outside it), [`route_transacted_block_joined_batch_atomic`]
//! (a joined batch never commits the block mid-route), and
//! [`route_transacted_block_borrows_producer_session`] (all joined steps ride
//! the session's one connection on a `max_connections=1` pool).
//!
//! Join membership is explicit: only `transactionMode=Managed` `sql:` steps
//! (`joins_block`) join a block, so every route fixture here names the mode on
//! its in-block URIs while the out-of-block `direct:` callee uses the default
//! `Auto`. [`managed_inside_transacted_block_joins_the_transaction`],
//! [`auto_inside_a_block_stays_autonomous`], and
//! [`managed_producer_uses_the_joined_handle`] pin the membership contract at
//! the route tier.
//!
//! [`pg_p1_deferred_fk_violation_at_commit`] and
//! [`pg_p2_backend_killed_mid_commit_is_uncertain`] are the route-tier
//! realizations of probes P1/P2: the typed finalization error surfaces
//! through the route's dead-letter exchange, not through a hand-built
//! segment. [`pg_p3_cancel_before_and_after_handoff`] pins both sides of the
//! cancellation cutoff on the real [`SqlTxSession`] (segment tier — the route
//! layer cannot inject the timing).
//!
//! [`pg_p4_rollback_hygiene_and_poisoning`],
//! [`pg_p5_acquire_timeout_bounded`], and [`pg_p6_try_lock_fails_fast`] are
//! the 2.2 realizations: P4/P5 at the route tier (a real block on a
//! `max_connections=1` pool) and P6 at the slot tier, where the real
//! `SqlTxSession` plus the real `sql:` producer's join branch create the
//! contention a route cannot (a parallel split inside a block is
//! load-rejected). [`pg_lend_dropped_mid_statement_marks_rollback_only`]
//! pins the lend drop guard: a lend future dropped mid-statement marks the
//! session `rollback_only` and the block rolls back.

#![cfg(feature = "integration-tests")]

mod support;

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use camel_api::CamelError;
use camel_api::Exchange;
use camel_api::OutcomePipeline;
use camel_api::OutcomeSegment;
use camel_api::PipelineOutcome;
use camel_api::body::Body;
use camel_api::datasource::DatasourceCatalog;
use camel_api::datasource::DatasourceConfig;
use camel_api::datasource::DatasourceHandle;
use camel_api::datasource::GetPoolFuture;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::splitter::SplitExpression;
use camel_api::splitter::SplitterConfig;
use camel_api::transaction::OpenSessionFuture;
use camel_api::transaction::TransactionError;
use camel_api::transaction::TransactionManager;
use camel_api::transaction::TransactionOutcome;
use camel_api::transaction::TransactionSession;
use camel_api::transaction::join::BlockSession;
use camel_api::transaction::join::JoinScope;
use camel_api::transaction::join::current_block_session;
use camel_builder::RouteBuilder;
use camel_builder::StepAccumulator;
use camel_component_api::BoxProcessor;
use camel_component_api::Message;
use camel_component_api::test_support::log_capture::capture_logs_async;
use camel_component_sql::SqlComponent;
use camel_component_sql::SqlGlobalConfig;
use camel_component_sql::SqlTransactionManager;
use camel_component_sql::SqlTxSession;
use camel_core::route::BuilderStep;
use camel_core::transacted_segment::TransactedSegment;
use camel_test::CamelTestContext;
use sqlx::AnyPool;
use tower::ServiceExt;

use support::wait::wait_until;

/// Datasource name every fixture names in its typed errors.
const DS: &str = "pg";

/// Block entry + 30 s: the segment's own bound, mirrored by the test manager.
const BLOCK_DEADLINE: Duration = Duration::from_secs(30);

/// Acquisition bound used by every fixture except P5 (which owns its own).
const ACQUIRE: Duration = Duration::from_secs(5);

/// Exchange handed to the segment; the fixtures assert transaction outcomes,
/// not body content.
fn exchange() -> Exchange {
    Exchange::new(Message::new(Body::Empty))
}

// ── Database selection ────────────────────────────────────────────────────

/// `SQLTRANS_PG_URL` when set, else the shared testcontainers PostgreSQL.
///
/// The override exists for hosts whose mapped-container-port data leg is dead
/// (see the module docs); the default path is the CI-owned one.
async fn pg_url() -> &'static str {
    static OVERRIDE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    if let Some(url) = OVERRIDE.get() {
        return url;
    }
    if let Ok(url) = std::env::var("SQLTRANS_PG_URL") {
        return OVERRIDE.get_or_init(|| Box::leak(url.into_boxed_str()));
    }
    support::postgres::shared_postgres().await
}

/// Test-binary boot guard, reached by every fixture through [`new_pool`].
///
/// `capture_logs_async` captures CURRENT-THREAD events only and installs no
/// global default, while `tracing` caches each callsite's `Interest`
/// process-wide from its first macro execution. A fixture that first reaches
/// the finalization log callsites without a subscriber caches
/// `Interest::never`, so a later thread-local capture silently drops the
/// event. `support::init_tracing()` installs the process-wide subscriber
/// (`try_init`, idempotent) before any fixture runs its first statement;
/// the same heal pattern as camel-core's
/// `ensure_global_tracing_default` (fix c3853198; bd rc-img5).
fn install_drivers() {
    support::init_tracing();
    support::install_crypto_provider();
    sqlx::any::install_default_drivers();
}

async fn new_pool(url: &str, max_connections: u32, acquire_timeout: Duration) -> AnyPool {
    install_drivers();
    tokio::time::timeout(
        Duration::from_secs(30),
        sqlx::any::AnyPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(acquire_timeout)
            .connect(url),
    )
    .await
    .expect("sql pool connect timed out after 30s")
    .expect("failed to connect to PostgreSQL")
}

async fn run_sql(pool: &AnyPool, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("statement failed: {sql}: {error}"));
}

async fn run_ddl(pool: &AnyPool, statements: &[&str]) {
    for statement in statements {
        run_sql(pool, statement).await;
    }
}

async fn scalar_i64(pool: &AnyPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("scalar query failed: {sql}: {error}"))
}

/// Bounded pool acquisition: a fixture never parks on the pool without a
/// deadline.
async fn acquire_conn(pool: &AnyPool) -> sqlx::pool::PoolConnection<sqlx::Any> {
    tokio::time::timeout(Duration::from_secs(5), pool.acquire())
        .await
        .expect("pool acquisition exceeded the 5 s fixture bound")
        .expect("pool connection")
}

async fn table_count(pool: &AnyPool, table: &str) -> i64 {
    scalar_i64(pool, &format!("SELECT COUNT(*) FROM {table}")).await
}

// ── Test-only manager + body ──────────────────────────────────────────────

/// `TransactionManager` over a real pool: the step-9 `SqlTransactionManager`
/// stand-in. `open_session` is exactly the production sequence (checkout +
/// hygiene through [`SqlTxSession::open_on_pool`]).
struct PgManager {
    pool: AnyPool,
    acquire_deadline: Duration,
}

impl TransactionManager for PgManager {
    fn datasource(&self) -> &str {
        DS
    }

    fn open_session(&self) -> OpenSessionFuture<'_> {
        Box::pin(async move {
            let block_abs = tokio::time::Instant::now() + BLOCK_DEADLINE;
            SqlTxSession::open_on_pool(DS, &self.pool, block_abs, self.acquire_deadline)
                .await
                .map(|session| Arc::new(session) as Arc<dyn TransactionSession>)
        })
    }

    fn acquire_deadline(&self) -> Duration {
        self.acquire_deadline
    }
}

/// A [`TransactedSegment`] over a real pool with `body` as its block body.
fn segment(
    pool: &AnyPool,
    acquire_deadline: Duration,
    body: impl OutcomePipeline + 'static,
) -> TransactedSegment {
    let manager: Arc<dyn TransactionManager> = Arc::new(PgManager {
        pool: pool.clone(),
        acquire_deadline,
    });
    TransactedSegment::new(DS, manager, OutcomeSegment::new(Box::new(body)))
}

/// The block body: joins the segment's `BLOCK_SESSION` (the real join path a
/// compiled `sql:` step will use), begins lazily on the first statement, and
/// runs its static statements on the session's own connection.
///
/// The optional PID observer runs while the statement's transaction is still
/// open (`idle in transaction`), so P2 can name the backend the deferred
/// trigger kills even though the kill loses the COMMIT acknowledgment.
#[derive(Clone)]
struct SessionBody {
    statements: Vec<&'static str>,
    pid_observer: Option<(AnyPool, Arc<StdMutex<Option<i32>>>)>,
}

impl SessionBody {
    fn statements(statements: Vec<&'static str>) -> Self {
        Self {
            statements,
            pid_observer: None,
        }
    }

    fn with_pid_observer(
        statements: Vec<&'static str>,
        pool: &AnyPool,
        cell: Arc<StdMutex<Option<i32>>>,
    ) -> Self {
        Self {
            statements,
            pid_observer: Some((pool.clone(), cell)),
        }
    }
}

impl OutcomePipeline for SessionBody {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        Box::pin(async move {
            let block = current_block_session()
                .expect("a transacted body always runs inside a BLOCK_SESSION scope");
            let session = block.session();
            let any: Arc<dyn Any + Send + Sync> = session;
            let Ok(sql_session) = any.downcast::<SqlTxSession>() else {
                panic!("BLOCK_SESSION did not carry a SqlTxSession");
            };

            sql_session
                .begin()
                .await
                .expect("lazy BEGIN on the block session");
            for statement in &self.statements {
                sql_session
                    .exec_statement_for_test(statement)
                    .await
                    .unwrap_or_else(|error| panic!("block body statement failed: {error}"));
            }

            if let Some((pool, cell)) = &self.pid_observer {
                let pid: i32 = sqlx::query_scalar(
                    "SELECT pid FROM pg_stat_activity \
                     WHERE state = 'idle in transaction' \
                       AND query LIKE '%sqltrans_p2_rows%'",
                )
                .fetch_one(pool)
                .await
                .expect("the observer cannot see the block's idle-in-transaction backend");
                *cell
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(pid);
            }

            PipelineOutcome::Completed(exchange)
        })
    }
}

// ── P1 ────────────────────────────────────────────────────────────────────

/// Serializes the two 23503 fixtures below: they share one table pair because
/// the statements sent on the session connection are static text, so the
/// suite's parallel default must not race their DDL.
static DEFERRED_FK_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn hold_deferred_fk_lock() -> tokio::sync::MutexGuard<'static, ()> {
    tokio::time::timeout(Duration::from_secs(60), DEFERRED_FK_LOCK.lock())
        .await
        .expect("the 23503 fixture lock must free within the suite's bound")
}

/// P1 — frozen fixture `transacted_commit_deferred_fk`: a deferred FK
/// violation is detected only at COMMIT and maps to the typed
/// `CommitFailed`; no row persists and the pool stays usable.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_commit_deferred_fk() {
    assert_deferred_fk_commit_rejected().await;
}

/// Frozen fixture `transacted_commit_rejected` (spec cancellation cutoff): the
/// spec's two scenarios point at the same 23503 flow — a COMMIT returning a
/// database error fails typed and cleans up, and the deferred-FK shape is the
/// PostgreSQL form of it. Thin alias over the `transacted_commit_deferred_fk`
/// body.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_commit_rejected() {
    assert_deferred_fk_commit_rejected().await;
}

async fn assert_deferred_fk_commit_rejected() {
    let _serial = hold_deferred_fk_lock().await;
    let url = pg_url().await;
    let pool = new_pool(url, 4, ACQUIRE).await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS sqltrans_p1_child CASCADE",
            "DROP TABLE IF EXISTS sqltrans_p1_parent CASCADE",
            "CREATE TABLE sqltrans_p1_parent (id BIGINT PRIMARY KEY)",
            "CREATE TABLE sqltrans_p1_child (\
                 id SERIAL PRIMARY KEY, \
                 pid BIGINT REFERENCES sqltrans_p1_parent(id) \
                     DEFERRABLE INITIALLY DEFERRED)",
        ],
    )
    .await;

    let mut segment = segment(
        &pool,
        ACQUIRE,
        SessionBody::statements(vec!["INSERT INTO sqltrans_p1_child (pid) VALUES (999)"]),
    );
    let outcome = segment.run(exchange()).await;

    // The INSERT was accepted inside the transaction (the body completed it);
    // COMMIT is where PostgreSQL answers 23503.
    match outcome {
        PipelineOutcome::Failed(camel_api::CamelError::Transaction(
            TransactionError::CommitFailed { datasource, reason },
        )) => {
            assert_eq!(datasource, DS, "CommitFailed names the datasource");
            assert!(
                reason.contains("23503"),
                "CommitFailed reason carries SQLSTATE 23503: {reason}"
            );
            assert!(
                reason.contains("sqltrans_p1_child_pid_fkey"),
                "CommitFailed reason names the constraint: {reason}"
            );
        }
        other => panic!("expected typed CommitFailed, got {other:?}"),
    }

    assert_eq!(
        table_count(&pool, "sqltrans_p1_child").await,
        0,
        "the rejected COMMIT must persist no row"
    );
    assert_eq!(
        scalar_i64(&pool, "SELECT 1").await,
        1,
        "the pool must stay usable after the rejected COMMIT"
    );
}

// ── P2 ────────────────────────────────────────────────────────────────────

/// P2 — the spec's backend-termination `CommitUncertain` fixture: a backend
/// killed inside COMMIT loses the acknowledgment (`FATAL 57P01`) →
/// `CommitUncertain`, never a rollback claim; the pool then serves a NEW
/// backend PID. (The "Block timeout" note: "exercised in the Docker suite by
/// terminating the backend at COMMIT from a server-side trigger
/// (`pg_terminate_backend` in a deferred trigger), so the client's COMMIT
/// acknowledgment is lost".)
///
/// NOT the frozen cancellation-timing fixture
/// `transacted_cancel_after_commit_lost` — no pipeline cancellation is
/// delivered here (CANCEL_TOKEN is camel-core crate-private); that scenario
/// lives at the segment tier in `camel-core::transacted_segment`.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_backend_kill_commit_uncertain() {
    let url = pg_url().await;
    let pool = new_pool(url, 4, ACQUIRE).await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS sqltrans_p2_rows CASCADE",
            "DROP FUNCTION IF EXISTS sqltrans_p2_kill() CASCADE",
            "CREATE TABLE sqltrans_p2_rows (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE OR REPLACE FUNCTION sqltrans_p2_kill() RETURNS trigger \
             LANGUAGE plpgsql AS $$ \
             BEGIN \
                 PERFORM pg_terminate_backend(pg_backend_pid()); \
                 RETURN NEW; \
             END $$",
            "CREATE CONSTRAINT TRIGGER sqltrans_p2_kill_trg \
             AFTER INSERT ON sqltrans_p2_rows \
             DEFERRABLE INITIALLY DEFERRED \
             FOR EACH ROW EXECUTE FUNCTION sqltrans_p2_kill()",
        ],
    )
    .await;

    let killed = Arc::new(StdMutex::new(None::<i32>));
    let mut segment = segment(
        &pool,
        ACQUIRE,
        SessionBody::with_pid_observer(
            vec!["INSERT INTO sqltrans_p2_rows (note) VALUES ('p2')"],
            &pool,
            Arc::clone(&killed),
        ),
    );
    let outcome = segment.run(exchange()).await;

    match outcome {
        PipelineOutcome::Failed(camel_api::CamelError::Transaction(
            TransactionError::CommitUncertain { datasource },
        )) => assert_eq!(datasource, DS, "CommitUncertain names the datasource"),
        other => panic!("expected CommitUncertain (never a rollback claim), got {other:?}"),
    }

    let killed_pid = killed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .expect("the body must observe the backend before COMMIT kills it");

    assert_eq!(
        table_count(&pool, "sqltrans_p2_rows").await,
        0,
        "the commit aborted with the backend, so no row persists"
    );

    let replacement: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&pool)
        .await
        .expect("the pool must serve a replacement backend after the kill");
    assert_ne!(
        replacement, killed_pid,
        "the pool must serve a NEW backend pid after the killed one"
    );
}

// ── P3a ───────────────────────────────────────────────────────────────────

/// P3a: cancellation before the driver handoff → bounded rollback, no write.
///
/// The segment-level cancellation point (`CANCEL_TOKEN`, a camel-core
/// crate-private task-local) is not installable from this suite, so the
/// fixture pins the exact action the segment issues on that path: the
/// session's total `rollback()` before any COMMIT handoff.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_cancel_before_commit() {
    let url = pg_url().await;
    let pool = new_pool(url, 4, ACQUIRE).await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS sqltrans_p3a_rows CASCADE",
            "CREATE TABLE sqltrans_p3a_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let session = SqlTxSession::open_on_pool(
        DS,
        &pool,
        tokio::time::Instant::now() + BLOCK_DEADLINE,
        ACQUIRE,
    )
    .await
    .expect("session opens on a healthy pool");
    session.begin().await.expect("lazy BEGIN");
    session
        .exec_statement_for_test("INSERT INTO sqltrans_p3a_rows (note) VALUES ('pre-cutoff')")
        .await
        .expect("the pre-cutoff write is accepted inside the transaction");

    let started = std::time::Instant::now();
    let outcome = session.rollback().await.expect("bounded rollback");
    let elapsed = started.elapsed();

    assert_eq!(
        outcome,
        TransactionOutcome::RolledBack,
        "the pre-cutoff path rolls back"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "rollback must stay inside the 5 s finalize grace, took {elapsed:?}"
    );
    assert_eq!(
        table_count(&pool, "sqltrans_p3a_rows").await,
        0,
        "no partial write persists"
    );
}

// ── P3b ───────────────────────────────────────────────────────────────────

/// P3b: after an acknowledged COMMIT a stray ROLLBACK is a server-side no-op
/// and the committed row survives.
///
/// The post-cutoff invariant is observed on the committed side: the block
/// resolves `Completed`, and with `max_connections=1` the stray `ROLLBACK`
/// runs on the same backend that committed — PostgreSQL answers `Ok` with a
/// "no transaction in progress" warning, and the row persists.
///
/// NOT the frozen cancellation-timing fixture
/// `transacted_cancel_after_commit_ack` — no pipeline cancellation is
/// delivered here; that scenario lives at the segment tier in
/// `camel-core::transacted_segment`.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_commit_ack_stray_rollback_noop() {
    let url = pg_url().await;
    let pool = new_pool(url, 1, ACQUIRE).await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS sqltrans_p3b_rows CASCADE",
            "CREATE TABLE sqltrans_p3b_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let mut segment = segment(
        &pool,
        ACQUIRE,
        SessionBody::statements(vec![
            "INSERT INTO sqltrans_p3b_rows (note) VALUES ('post-ack')",
        ]),
    );
    let outcome = segment.run(exchange()).await;
    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "an acknowledged COMMIT resolves the block as Completed, got {outcome:?}"
    );

    let mut conn = acquire_conn(&pool).await;
    sqlx::query("ROLLBACK")
        .execute(&mut *conn)
        .await
        .expect("a stray ROLLBACK after an acknowledged COMMIT is a server-side no-op");
    drop(conn);

    assert_eq!(
        table_count(&pool, "sqltrans_p3b_rows").await,
        1,
        "the committed row survives the stray ROLLBACK"
    );
}

// ── P4 ────────────────────────────────────────────────────────────────────

/// P4: admission hygiene discards a prior borrower's abandoned transaction
/// on the same backend, and the naive-`BEGIN` variant reproduces the
/// poisoning hazard that makes hygiene mandatory.
///
/// `max_connections=1` plus an explicit same-backend-PID assertion means a
/// pool replacement can never satisfy either half: the session and the naive
/// borrower provably run on the connection the abandoned transaction used.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_prior_borrower_discard() {
    let url = pg_url().await;

    // ── Half 1: hygiene discards the abandoned write ─────────────────────
    let pool = new_pool(url, 1, ACQUIRE).await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS sqltrans_p4_rows CASCADE",
            "CREATE TABLE sqltrans_p4_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let abandoned_pid = abandon_open_transaction(
        &pool,
        "BEGIN",
        "INSERT INTO sqltrans_p4_rows (note) VALUES ('abandoned')",
    )
    .await;

    let recycled_pid = current_backend_pid(&pool).await;
    assert_eq!(
        recycled_pid, abandoned_pid,
        "max_connections=1 must hand the next borrower the SAME backend \
         (a replacement cannot satisfy this fixture)"
    );

    let session = SqlTxSession::open_on_pool(
        DS,
        &pool,
        tokio::time::Instant::now() + BLOCK_DEADLINE,
        ACQUIRE,
    )
    .await
    .expect("session opens over the poisoned connection");
    session
        .begin()
        .await
        .expect("admission hygiene terminated the abandoned transaction");
    session
        .exec_statement_for_test("INSERT INTO sqltrans_p4_rows (note) VALUES ('block')")
        .await
        .expect("the block write is accepted");
    let outcome = session.commit().await.expect("COMMIT acknowledged");
    assert_eq!(outcome, TransactionOutcome::Committed);

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM sqltrans_p4_rows WHERE note = 'abandoned'",
        )
        .await,
        0,
        "the prior borrower's uncommitted write is discarded by hygiene"
    );
    assert_eq!(
        table_count(&pool, "sqltrans_p4_rows").await,
        1,
        "only the block's own row persists"
    );

    // ── Half 2: the naive-BEGIN poisoning hazard (the regression) ────────
    let naive_pool = new_pool(url, 1, ACQUIRE).await;
    run_ddl(
        &naive_pool,
        &[
            "DROP TABLE IF EXISTS sqltrans_p4_poison CASCADE",
            "CREATE TABLE sqltrans_p4_poison (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let abandoned_pid = abandon_open_transaction(
        &naive_pool,
        "BEGIN",
        "INSERT INTO sqltrans_p4_poison (note) VALUES ('prior-borrower')",
    )
    .await;

    let mut conn = acquire_conn(&naive_pool).await;
    let naive_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await
        .expect("backend pid of the re-borrowed connection");
    assert_eq!(
        naive_pid, abandoned_pid,
        "the naive borrower provably reuses the abandoned transaction's backend"
    );

    // No hygiene: PostgreSQL accepts the nested BEGIN with a WARNING only, so
    // the server keeps the PRIOR transaction and our COMMIT commits it.
    for statement in [
        "BEGIN",
        "INSERT INTO sqltrans_p4_poison (note) VALUES ('naive-1')",
        "BEGIN",
        "INSERT INTO sqltrans_p4_poison (note) VALUES ('naive-2')",
        "COMMIT",
    ] {
        sqlx::query(statement)
            .execute(&mut *conn)
            .await
            .unwrap_or_else(|error| panic!("naive statement failed: {statement}: {error}"));
    }
    drop(conn);

    assert_eq!(
        table_count(&naive_pool, "sqltrans_p4_poison").await,
        3,
        "without hygiene the block's COMMIT commits the prior borrower's row: \
         the documented poisoning hazard that makes hygiene mandatory"
    );
}

/// Runs `statements` on one pooled connection (leaving any `BEGIN` open) and
/// returns that backend's PID before dropping the connection back into the
/// pool, transaction still open.
async fn abandon_open_transaction(pool: &AnyPool, begin: &str, insert: &str) -> i32 {
    let mut conn = acquire_conn(pool).await;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await
        .expect("backend pid");
    for statement in [begin, insert] {
        sqlx::query(sqlx::AssertSqlSafe(statement.to_owned()))
            .execute(&mut *conn)
            .await
            .unwrap_or_else(|error| panic!("abandoned-tx statement failed: {statement}: {error}"));
    }
    // Dropping the `PoolConnection` returns it to the pool with the
    // transaction still open — exactly the prior-borrower state.
    drop(conn);
    pid
}

async fn current_backend_pid(pool: &AnyPool) -> i32 {
    sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(pool)
        .await
        .expect("backend pid")
}

// ── P5 ────────────────────────────────────────────────────────────────────

/// P5: pool exhaustion is bounded and typed — `PoolExhausted` names the
/// datasource, the configured `max_connections`, and the milliseconds spent
/// waiting.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_pool_exhausted_typed() {
    let url = pg_url().await;
    let pool = new_pool(url, 1, Duration::from_millis(800)).await;
    install_drivers();

    // Hold the pool's only connection for the whole acquire bound.
    let held = acquire_conn(&pool).await;

    let started = std::time::Instant::now();
    let error = SqlTxSession::open_on_pool(
        DS,
        &pool,
        tokio::time::Instant::now() + BLOCK_DEADLINE,
        Duration::from_millis(800),
    )
    .await
    .err()
    .expect("acquiring a held max_connections=1 pool must time out");
    let elapsed = started.elapsed();

    match error {
        TransactionError::PoolExhausted {
            datasource,
            max_connections,
            waited_ms,
        } => {
            assert_eq!(datasource, DS, "PoolExhausted names the datasource");
            assert_eq!(max_connections, 1, "PoolExhausted names the pool size");
            assert!(
                (700..=5_000).contains(&waited_ms),
                "waited_ms is measured from the acquire start: {waited_ms}"
            );
        }
        other => panic!("expected typed PoolExhausted, got {other:?}"),
    }
    assert!(
        elapsed < Duration::from_secs(5),
        "exhaustion must be bounded by the acquire deadline, took {elapsed:?}"
    );

    drop(held);
    assert_eq!(
        scalar_i64(&pool, "SELECT 1").await,
        1,
        "the pool stays usable after the typed exhaustion"
    );
}

// ── P6 ────────────────────────────────────────────────────────────────────

/// P6: a concurrent admission on a session whose single execution slot is
/// held returns the typed `Busy` immediately — no await, no hang.
///
/// The slot is held by a genuinely running statement: the fixture waits until
/// PostgreSQL reports the `pg_sleep` backend active (`pg_stat_activity`) and
/// only then attempts the admission, so the held-slot state is observed, not
/// raced.
#[tokio::test(flavor = "multi_thread")]
async fn transacted_busy_slot_deterministic() {
    let url = pg_url().await;
    let pool = new_pool(url, 4, ACQUIRE).await;

    let session = Arc::new(
        SqlTxSession::open_on_pool(
            DS,
            &pool,
            tokio::time::Instant::now() + BLOCK_DEADLINE,
            ACQUIRE,
        )
        .await
        .expect("session opens"),
    );

    let holder = Arc::clone(&session);
    let handle = tokio::spawn(async move {
        holder
            .exec_statement_for_test("SELECT pg_sleep(2) /* sqltrans_p6_busy */")
            .await
    });

    wait_until(
        "sqltrans_p6 busy statement active on the server",
        Duration::from_secs(5),
        Duration::from_millis(20),
        || {
            let pool = pool.clone();
            async move {
                let active: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM pg_stat_activity \
                     WHERE state = 'active' \
                       AND query LIKE '%sqltrans_p6_busy%'",
                )
                .fetch_one(&pool)
                .await
                .map_err(|error| error.to_string())?;
                Ok(active > 0)
            }
        },
    )
    .await
    .expect("the slot-holding statement never became active");

    let admitted = std::time::Instant::now();
    let error = session
        .begin()
        .await
        .expect_err("an admission on a held slot must fail typed, not await");
    assert!(
        matches!(&error, TransactionError::Busy { datasource } if datasource == DS),
        "expected typed Busy naming the datasource, got {error:?}"
    );
    assert!(
        admitted.elapsed() < Duration::from_secs(1),
        "Busy is decided by try_lock, never by awaiting the slot: took {:?}",
        admitted.elapsed()
    );

    // Release the slot deterministically before the session drops.
    handle.abort();
    let _ = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("the aborted slot-holder must finish promptly");
    drop(session);

    assert_eq!(
        scalar_i64(&pool, "SELECT 1").await,
        1,
        "the pool stays usable"
    );
}

// ── Route tier: the transacted executor (sqltrans-exec task 1.1) ──────────

/// Boot-shaped catalog: every datasource name resolves to the suite's PG
/// pool, exactly as the boot catalog hands a pool to both the
/// [`SqlTransactionManager`] and the `sql:` producer.
struct PgCatalog {
    pool: AnyPool,
    config: DatasourceConfig,
}

impl DatasourceCatalog for PgCatalog {
    fn get_config(&self, _name: &str) -> Option<DatasourceConfig> {
        Some(self.config.clone())
    }

    fn get_pool<'a>(&'a self, name: &'a str) -> GetPoolFuture<'a> {
        let pool = self.pool.clone();
        let name = name.to_string();
        Box::pin(async move {
            let inner: Arc<dyn Any + Send + Sync> = Arc::new(pool);
            Ok(DatasourceHandle::new(name, "sqlx".to_string(), inner))
        })
    }

    fn register_factory(
        &self,
        _kind: &str,
        _factory: Arc<dyn camel_api::datasource::PoolFactory>,
    ) -> Result<(), CamelError> {
        Ok(())
    }
}

fn fixture_datasource_config(url: &str, max_connections: u32) -> DatasourceConfig {
    DatasourceConfig {
        db_url: url.to_string(),
        provider: Some("sqlx".to_string()),
        max_connections: Some(max_connections),
        min_connections: Some(1),
        idle_timeout_secs: None,
        max_lifetime_secs: None,
        // The host-network container has no TLS listener.
        ssl_mode: Some("disable".to_string()),
        ssl_root_cert: None,
        ssl_cert: None,
        ssl_key: None,
        extra: std::collections::HashMap::new(),
    }
}

/// Pool shape for one harness boot: the datasource pool's size plus the two
/// acquire bounds the fixtures vary independently.
///
/// The pool's sqlx `acquire_timeout` and the registered manager's
/// [`TransactionManager::acquire_deadline`] are separate knobs on purpose: P5
/// arms a SMALL manager bound while the pool's own timeout stays generous, so
/// the typed `PoolExhausted` provably comes from the session's deadline race
/// rather than from sqlx's `PoolTimedOut`.
#[derive(Debug, Clone, Copy)]
struct HarnessPool {
    max_connections: u32,
    /// sqlx's own acquire timeout on the datasource pool.
    pool_acquire: Duration,
    /// Override for the registered manager's acquire deadline; `None` keeps
    /// the production default (`DEFAULT_ACQUIRE_DEADLINE`).
    manager_acquire: Option<Duration>,
}

impl HarnessPool {
    const DEFAULT: Self = Self {
        max_connections: 4,
        pool_acquire: ACQUIRE,
        manager_acquire: None,
    };
}

/// Boots the route-tier harness: direct + mock + a catalog-backed
/// [`SqlComponent`], the catalog installed for canonical `transacted` URL
/// resolution, one [`SqlTransactionManager`] per datasource, and the
/// dead-letter channel on `mock:error`.
///
/// Mirrors bundle boot: catalog install, then manager registration
/// (`crates/camel-bundles/src/lib.rs`). The component carries the same
/// catalog because `?datasource=` endpoint creation resolves the datasource
/// there. Returns the pool the catalog serves so the fixture can arrange and
/// assert on the same datasource.
async fn boot_transacted_harness() -> (CamelTestContext, AnyPool) {
    boot_transacted_harness_with(HarnessPool::DEFAULT).await
}

/// [`boot_transacted_harness`] with an explicit pool shape (P4/P5 need
/// `max_connections=1`, P5 a small acquire bound).
async fn boot_transacted_harness_with(shape: HarnessPool) -> (CamelTestContext, AnyPool) {
    let url = pg_url().await;
    let pool = new_pool(url, shape.max_connections, shape.pool_acquire).await;
    let catalog: Arc<dyn DatasourceCatalog> = Arc::new(PgCatalog {
        pool: pool.clone(),
        config: fixture_datasource_config(url, shape.max_connections),
    });

    let h = CamelTestContext::builder()
        .with_direct()
        .with_mock()
        .with_component(SqlComponent::with_config_and_catalog(
            SqlGlobalConfig::default(),
            Arc::clone(&catalog),
        ))
        .build()
        .await;

    {
        let mut ctx = h.ctx().lock().await; // allow-test-wait: fresh harness; no live lock holders
        ctx.install_datasource_catalog(Arc::clone(&catalog))
            .expect("install the fixture datasource catalog");
        let manager = SqlTransactionManager::new(DS, Arc::clone(&catalog));
        let manager = match shape.manager_acquire {
            Some(acquire_deadline) => manager.with_acquire_deadline(acquire_deadline),
            None => manager,
        };
        let manager: Arc<dyn TransactionManager> = Arc::new(manager);
        ctx.register_transaction_manager(DS, manager)
            .expect("register the pg transaction manager");
        ctx.set_error_handler(ErrorHandlerConfig::dead_letter_channel("mock:error"))
            .await;
    }

    (h, pool)
}

/// Route fixture `route_transacted_block_commits`: a `transacted("pg")`
/// block over the full two-step outbox shape — an UPDATE of a seeded order
/// row and an INSERT of its outbox message, both joined `sql:` steps —
/// lowers, runs, and commits BOTH writes.
///
/// Task 1.1 authored the one-INSERT shape; task 2.3 extended it to the
/// outbox pair (the fixture name is unchanged). The rollback twin is
/// [`route_transacted_block_rolls_back_all_steps`]; joining is proved by the
/// task-2.3 fixtures that follow.
#[tokio::test(flavor = "multi_thread")]
async fn route_transacted_block_commits() {
    const ROUTE_ID: &str = "t626-route";

    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_outbox_messages CASCADE",
            "DROP TABLE IF EXISTS t626_outbox_orders CASCADE",
            "CREATE TABLE t626_outbox_orders (id BIGINT PRIMARY KEY, status TEXT NOT NULL)",
            "CREATE TABLE t626_outbox_messages (\
                 id SERIAL PRIMARY KEY, order_id BIGINT NOT NULL, note TEXT)",
            "INSERT INTO t626_outbox_orders (id, status) VALUES (1, 'pending')",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id(ROUTE_ID)
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:update t626_outbox_orders set status = 'committed' \
                     where id = 1?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                BuilderStep::To(
                    "sql:insert into t626_outbox_messages (order_id, note) \
                     values (1, 'committed')?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");

    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    let status = h
        .ctx()
        .lock() // allow-test-wait: harness ctx mutex test-owned and uncontended in-test
        .await
        .runtime_route_status(ROUTE_ID)
        .await
        .expect("runtime route status query")
        .expect("the fixture route must be registered");
    assert_eq!(status, "Started", "the transacted route must be running");

    support::send_to_direct(&h, "direct:start", exchange())
        .await
        .expect("direct send to direct:start failed");

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_outbox_orders WHERE status = 'committed'",
        )
        .await,
        1,
        "the committed block must persist the joined UPDATE"
    );
    assert_eq!(
        table_count(&pool, "t626_outbox_messages").await,
        1,
        "the committed block must persist the joined outbox INSERT"
    );

    if let Some(error_ep) = h.mock().get_endpoint("error") {
        let errors = error_ep.get_received_exchanges().await;
        assert!(
            errors.is_empty(),
            "the committed block must not dead-letter: {:?}",
            errors.first().map(|failed| &failed.error)
        );
    }

    h.stop().await;
}

// ── P1–P3 frozen probes (sql-transacted-executor task 2.1) ────────────────

/// The exchanges the harness's synthetic dead-letter handler forwarded to
/// `mock:error`. Waits for at least one before snapshotting.
async fn dead_letter_exchanges(h: &CamelTestContext) -> Vec<Exchange> {
    let endpoint = h
        .mock()
        .get_endpoint("error")
        .expect("the harness dead-letters a failed route to mock:error");
    endpoint.await_exchanges(1, Duration::from_secs(5)).await;
    endpoint.get_received_exchanges().await
}

/// P1 (probe digest: deferred FK detected only at COMMIT) — route tier: a
/// joined `sql:` insert violates a `DEFERRABLE INITIALLY DEFERRED` foreign key;
/// the rejection surfaces at the block's COMMIT as the typed `CommitFailed`
/// naming the datasource and the constraint, no row persists in either table,
/// and the pool stays usable.
#[tokio::test(flavor = "multi_thread")]
async fn pg_p1_deferred_fk_violation_at_commit() {
    // The deferred-FK/trigger DDL overlaps the other P1/P2 fixtures.
    let _serial = hold_deferred_fk_lock().await;
    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_fk_child CASCADE",
            "DROP TABLE IF EXISTS t626_fk_parent CASCADE",
            "CREATE TABLE t626_fk_parent (id BIGINT PRIMARY KEY)",
            "CREATE TABLE t626_fk_child (\
                 id SERIAL PRIMARY KEY, \
                 pid BIGINT REFERENCES t626_fk_parent(id) \
                     DEFERRABLE INITIALLY DEFERRED)",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-p1-route")
        .transacted(
            DS,
            [BuilderStep::To(
                "sql:insert into t626_fk_child (pid) values (999)\
                 ?datasource=pg&transactionMode=Managed"
                    .to_string(),
            )],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    support::send_to_direct(&h, "direct:start", exchange())
        .await
        .expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the rejected COMMIT must produce exactly one dead letter"
    );
    match &letters[0].error {
        Some(CamelError::Transaction(TransactionError::CommitFailed { datasource, reason })) => {
            assert_eq!(datasource, DS, "CommitFailed names the datasource");
            assert!(
                reason.contains("23503"),
                "CommitFailed reason carries SQLSTATE 23503: {reason}"
            );
            assert!(
                reason.contains("t626_fk_child_pid_fkey"),
                "CommitFailed reason names the constraint: {reason}"
            );
        }
        other => panic!("expected typed CommitFailed, got {other:?}"),
    }

    assert_eq!(
        table_count(&pool, "t626_fk_child").await,
        0,
        "the rejected COMMIT must persist no child row"
    );
    assert_eq!(
        table_count(&pool, "t626_fk_parent").await,
        0,
        "the rejected COMMIT must persist no parent row"
    );
    assert_eq!(
        scalar_i64(&pool, "SELECT 1").await,
        1,
        "the pool must stay usable after the rejected COMMIT"
    );

    h.stop().await;
}

/// P2 (probe digest: backend killed inside COMMIT) — route tier: a deferred
/// constraint trigger calls `pg_terminate_backend(pg_backend_pid())`, so the
/// joined INSERT's COMMIT loses its acknowledgment (`FATAL 57P01`). The route
/// surfaces the typed `CommitUncertain` (never a rollback claim), no row
/// persists through a fresh connection, the pool serves a replacement backend,
/// and after the trigger is dropped a later exchange on the SAME route commits
/// on a different backend pid.
///
/// The pid-naming presumes the block's single-session borrowing: every joined
/// step of a block borrows the block's ONE session connection, so the marker's
/// backend is the backend the deferred trigger kills at COMMIT. Cross-pinned
/// by `route_transacted_block_borrows_producer_session` (task 2.3).
#[tokio::test(flavor = "multi_thread")]
async fn pg_p2_backend_killed_mid_commit_is_uncertain() {
    // The deferred-FK/trigger DDL overlaps the other P1/P2 fixtures.
    let _serial = hold_deferred_fk_lock().await;
    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_kill CASCADE",
            "DROP FUNCTION IF EXISTS t626_kill_fn() CASCADE",
            "CREATE TABLE t626_kill (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE OR REPLACE FUNCTION t626_kill_fn() RETURNS trigger \
             LANGUAGE plpgsql AS $$ \
             BEGIN \
                 PERFORM pg_terminate_backend(pg_backend_pid()); \
                 RETURN NEW; \
             END $$",
            "CREATE CONSTRAINT TRIGGER t626_kill_trg \
             AFTER INSERT ON t626_kill \
             DEFERRABLE INITIALLY DEFERRED \
             FOR EACH ROW EXECUTE FUNCTION t626_kill_fn()",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-p2-route")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:insert into t626_kill (note) values ('p2')\
                     ?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                // Held briefly so the observer can name the baked backend pid
                // before the deferred trigger kills it at COMMIT; last so the
                // successful run's body carries the pid.
                BuilderStep::To(
                    "sql:select pg_backend_pid() as pid from pg_sleep(0.5) \
                     /* t626_p2_marker */?datasource=pg&transactionMode=Managed&outputType=SelectOne"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    // The block's FIRST joined statement observes the backend it runs on; the
    // deferred trigger kills that same backend inside COMMIT, so the observer
    // names the killed pid even though the acknowledgment is lost.
    let killed = Arc::new(StdMutex::new(None::<i32>));
    let observer = tokio::spawn({
        let pool = pool.clone();
        let killed = Arc::clone(&killed);
        async move {
            wait_until(
                "t626_p2 marker backend active in pg_stat_activity",
                Duration::from_secs(10),
                Duration::from_millis(10),
                || {
                    let pool = pool.clone();
                    let killed = Arc::clone(&killed);
                    async move {
                        let pid: Option<i32> = sqlx::query_scalar(
                            "SELECT pid FROM pg_stat_activity \
                             WHERE state = 'active' \
                               AND query LIKE '%t626_p2_marker%' \
                             LIMIT 1",
                        )
                        .fetch_optional(&pool)
                        .await
                        .map_err(|error| error.to_string())?;
                        if let Some(pid) = pid {
                            *killed
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(pid);
                            Ok(true)
                        } else {
                            Ok(false)
                        }
                    }
                },
            )
            .await
            .expect("the block's marker statement never became active");
        }
    });

    support::send_to_direct(&h, "direct:start", exchange())
        .await
        .expect("a failed block is dead-lettered by the harness error handler");
    observer
        .await // allow-test-wait: bounded by the observer's own wait_until deadline
        .expect("the pid observer task must not panic");

    let killed_pid = killed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .expect("the observer must capture the block's backend pid");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the lost COMMIT acknowledgment must produce exactly one dead letter"
    );
    let error = match &letters[0].error {
        Some(error) => error,
        None => panic!("the dead letter must carry the finalization error"),
    };
    assert!(
        matches!(
            error,
            CamelError::Transaction(TransactionError::CommitUncertain { datasource })
                if datasource == DS
        ),
        "expected typed CommitUncertain naming the datasource, got {error:?}"
    );
    let text = format!("{error}");
    assert!(
        text.contains("uncertain"),
        "the CommitUncertain display must report the uncertainty: {text}"
    );
    assert!(
        !text.to_lowercase().contains("rolled back"),
        "CommitUncertain must never claim a rollback: {text}"
    );

    assert_eq!(
        table_count(&pool, "t626_kill").await,
        0,
        "the commit aborted with the backend, so no row persists"
    );

    let replacement_pid = current_backend_pid(&pool).await;
    assert_ne!(
        replacement_pid, killed_pid,
        "the pool must serve a NEW backend pid after the killed one"
    );

    // Drop the kill trigger so the SAME route can commit on a later exchange.
    run_sql(&pool, "DROP TRIGGER IF EXISTS t626_kill_trg ON t626_kill").await;

    let completed = support::send_to_direct(&h, "direct:start", exchange())
        .await
        .expect("after the kill trigger is dropped the route must succeed");
    let Body::Json(json) = &completed.input.body else {
        panic!(
            "the committed block must return the marker select's row, got {:?}",
            completed.input.body
        );
    };
    let after_pid = json
        .get("pid")
        .and_then(serde_json::Value::as_i64)
        .and_then(|pid| i32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the marker select must return the backend pid, body: {json}"));
    assert_ne!(
        after_pid, killed_pid,
        "the later exchange must run on a DIFFERENT backend pid"
    );
    assert_eq!(
        table_count(&pool, "t626_kill").await,
        1,
        "the later exchange commits its row on the replacement backend"
    );

    h.stop().await;
}

/// P3 (probe digest: the cancellation cutoff has two stable sides) —
/// segment/session tier: cancellation before the driver handoff rolls back
/// within the 5 s finalize grace and persists nothing; after an acknowledged
/// COMMIT a stray `ROLLBACK` is a server-side no-op and the committed row
/// survives. Both halves run sequentially on one `max_connections=1` pool so
/// the stray `ROLLBACK` provably runs on the committing backend.
///
/// This fixture intentionally restates `transacted_cancel_before_commit` and
/// `transacted_commit_ack_stray_rollback_noop` at the spec-mandated `pg_p3_*`
/// name; the `max_connections=1` half is what makes the stray-ROLLBACK
/// same-backend proof airtight (a replacement connection cannot satisfy it).
#[tokio::test(flavor = "multi_thread")]
async fn pg_p3_cancel_before_and_after_handoff() {
    let url = pg_url().await;
    let pool = new_pool(url, 1, ACQUIRE).await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_p3_rows CASCADE",
            "CREATE TABLE t626_p3_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    // ── Before the handoff: bounded rollback, no write ──────────────────
    let session = SqlTxSession::open_on_pool(
        DS,
        &pool,
        tokio::time::Instant::now() + BLOCK_DEADLINE,
        ACQUIRE,
    )
    .await
    .expect("session opens on a healthy pool");
    session.begin().await.expect("lazy BEGIN");
    session
        .exec_statement_for_test("INSERT INTO t626_p3_rows (note) VALUES ('pre-cutoff')")
        .await
        .expect("the pre-cutoff write is accepted inside the transaction");

    let started = std::time::Instant::now();
    let outcome = session.rollback().await.expect("bounded rollback");
    let elapsed = started.elapsed();

    assert_eq!(
        outcome,
        TransactionOutcome::RolledBack,
        "the pre-cutoff path rolls back"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "rollback must stay inside the 5 s finalize grace, took {elapsed:?}"
    );
    assert_eq!(
        table_count(&pool, "t626_p3_rows").await,
        0,
        "no pre-cutoff write persists"
    );
    drop(session);

    // ── After an acknowledged COMMIT: stray ROLLBACK is a no-op ─────────
    let mut segment = segment(
        &pool,
        ACQUIRE,
        SessionBody::statements(vec!["INSERT INTO t626_p3_rows (note) VALUES ('post-ack')"]),
    );
    let outcome = segment.run(exchange()).await;
    assert!(
        matches!(outcome, PipelineOutcome::Completed(_)),
        "an acknowledged COMMIT resolves the block as Completed, got {outcome:?}"
    );

    let mut conn = acquire_conn(&pool).await;
    sqlx::query("ROLLBACK")
        .execute(&mut *conn)
        .await
        .expect("a stray ROLLBACK after an acknowledged COMMIT is a server-side no-op");
    drop(conn);

    assert_eq!(
        table_count(&pool, "t626_p3_rows").await,
        1,
        "the committed row survives the stray ROLLBACK"
    );
}

// ── P4–P6 + dropped lend (sql-transacted-executor task 2.2) ───────────────

/// Creates the REAL `sql:` producer for `uri` exactly as the route compiler
/// does (component endpoint → producer), so a fixture can drive the joined
/// lend path at the slot tier — the one lend caller reachable outside
/// `camel-component-sql` (`SqlTxSession::lend` is crate-private there).
async fn joined_producer(h: &CamelTestContext, uri: &str) -> BoxProcessor {
    let ctx = h.ctx().lock().await; // allow-test-wait: harness ctx mutex test-owned and uncontended in-test
    let producer_ctx = ctx.producer_context();
    let component = ctx
        .registry()
        .get("sql")
        .expect("the harness registers the sql component");
    let endpoint = component
        .create_endpoint(uri, &*ctx)
        .unwrap_or_else(|error| panic!("sql endpoint for {uri}: {error}"));
    endpoint
        .create_producer(support::test_rt(), &producer_ctx)
        .unwrap_or_else(|error| panic!("sql producer for {uri}: {error}"))
}

/// Runs one REAL joined `sql:` producer call against the block session
/// installed on this task — the runtime join path (baked scope + block
/// session), not a test-only stand-in.
async fn joined_call(
    block: BlockSession,
    scope: JoinScope,
    producer: BoxProcessor,
) -> Result<Exchange, CamelError> {
    scope
        .set(block.enter(async move { producer.oneshot(exchange()).await }))
        .await
}

/// Polls `fut` once; `true` when it stayed pending after that poll.
///
/// The slot-tier fixtures use this to hold the session's admission slot
/// deterministically: the first poll acquires the slot and leaves the
/// statement in flight, so the next admission is decided by `try_lock` alone.
fn poll_once_pending<F: Future>(pinned: &mut Pin<&mut F>) -> bool {
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    matches!(pinned.as_mut().poll(&mut cx), std::task::Poll::Pending)
}

/// P4 (probe digest: hygiene `ROLLBACK` before `BEGIN` discards a prior
/// borrower's abandoned transaction; the naive-`BEGIN` poisoning hazard is
/// what makes the hygiene mandatory) — route tier with `max_connections=1`.
///
/// An abandoned transaction (BEGIN + INSERT, connection dropped back into the
/// pool uncommitted) is left on the pool's single connection. The route's
/// transacted block then runs its own joined INSERT plus a joined
/// `pg_backend_pid()` select and commits. `max_connections=1` plus a
/// same-backend-PID assertion across both phases makes the discard
/// incontrovertible: a replacement connection could not satisfy it, and the
/// block's OWN joined statement reports the backend the abandoned transaction
/// used. Route completion is the no-deadlock proof: both joined steps borrow
/// the session's one connection instead of checking a second one out of the
/// single-slot pool.
///
/// This is P4's route-level hygiene half at the mandated name; the
/// naive-`BEGIN` poisoning half of the probe stays pinned by
/// [`transacted_prior_borrower_discard`] (segment/pool tier, where the raw
/// connection is reachable).
#[tokio::test(flavor = "multi_thread")]
async fn pg_p4_rollback_hygiene_and_poisoning() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_p4_rows CASCADE",
            "CREATE TABLE t626_p4_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    // Arrange: the prior borrower abandons an open transaction on the pool's
    // only connection.
    let abandoned_pid = abandon_open_transaction(
        &pool,
        "BEGIN",
        "INSERT INTO t626_p4_rows (note) VALUES ('abandoned')",
    )
    .await;

    // Same-backend proof, phase 1: the next borrower provably gets the very
    // backend carrying the abandoned transaction.
    assert_eq!(
        current_backend_pid(&pool).await,
        abandoned_pid,
        "max_connections=1 must hand the block the SAME backend as the abandoned \
         transaction (a replacement cannot satisfy this fixture)"
    );

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-p4-route")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:insert into t626_p4_rows (note) values ('block')\
                     ?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                // The block's OWN joined statement names the backend it runs
                // on, so the same-backend assertion does not rest on the pool.
                BuilderStep::To(
                    "sql:select pg_backend_pid() as pid from pg_sleep(0.01) \
                     /* t626_p4_marker */?datasource=pg&transactionMode=Managed&outputType=SelectOne"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    let completed = tokio::time::timeout(
        Duration::from_secs(20),
        support::send_to_direct(&h, "direct:start", exchange()),
    )
    .await
    .expect("the block must not deadlock on the max_connections=1 pool")
    .expect("the block's COMMIT is acknowledged");

    let Body::Json(json) = &completed.input.body else {
        panic!(
            "the committed block must return the marker select's row, got {:?}",
            completed.input.body
        );
    };
    let block_pid = json
        .get("pid")
        .and_then(serde_json::Value::as_i64)
        .and_then(|pid| i32::try_from(pid).ok())
        .unwrap_or_else(|| panic!("the marker select must return the backend pid, body: {json}"));
    assert_eq!(
        block_pid, abandoned_pid,
        "same-backend proof, phase 2: the block's joined statement ran on the \
         backend that carried the abandoned transaction"
    );

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_p4_rows WHERE note = 'abandoned'",
        )
        .await,
        0,
        "the prior borrower's uncommitted write is discarded by admission hygiene"
    );
    assert_eq!(
        table_count(&pool, "t626_p4_rows").await,
        1,
        "only the block's own row persists"
    );

    if let Some(error_ep) = h.mock().get_endpoint("error") {
        assert!(
            error_ep.get_received_exchanges().await.is_empty(),
            "the block commits, so nothing is dead-lettered"
        );
    }

    h.stop().await;
}

/// P5 (probe digest: `acquire_timeout` on a `max_connections=1` pool bounds
/// pool exhaustion) — route tier: one exchange's block holds the only
/// connection for its `pg_sleep`; a second exchange's block cannot check a
/// connection out and fails with the typed `PoolExhausted` naming the
/// datasource, `max_connections`, and the waited milliseconds, inside the
/// acquire bound.
///
/// The manager's acquire deadline is deliberately SMALLER than the pool's own
/// sqlx `acquire_timeout`, so the typed error provably comes from the
/// session's deadline race rather than from sqlx's `PoolTimedOut`. The
/// readiness probe uses its own pool: the datasource pool's only connection is
/// exactly what the holding block occupies.
#[tokio::test(flavor = "multi_thread")]
async fn pg_p5_acquire_timeout_bounded() {
    const HOLD: Duration = Duration::from_millis(800);
    const ACQUIRE_BOUND: Duration = Duration::from_millis(300);

    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        pool_acquire: ACQUIRE,
        manager_acquire: Some(ACQUIRE_BOUND),
    })
    .await;
    let observer = new_pool(pg_url().await, 2, ACQUIRE).await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_p5_rows CASCADE",
            "CREATE TABLE t626_p5_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let holder = RouteBuilder::from("direct:hold")
        .route_id("t626-p5-hold")
        .transacted(
            DS,
            [BuilderStep::To(format!(
                "sql:select pg_backend_pid() as pid from pg_sleep({}) \
                 /* t626_p5_hold */?datasource=pg&transactionMode=Managed&outputType=SelectOne",
                HOLD.as_secs_f64()
            ))],
        )
        .build()
        .expect("holder route builds");
    let victim = RouteBuilder::from("direct:victim")
        .route_id("t626-p5-victim")
        .transacted(
            DS,
            [BuilderStep::To(
                "sql:insert into t626_p5_rows (note) values ('victim')\
                 ?datasource=pg&transactionMode=Managed"
                    .to_string(),
            )],
        )
        .build()
        .expect("victim route builds");
    h.add_route(holder)
        .await
        .expect("the holding block must lower to a running segment");
    h.add_route(victim)
        .await
        .expect("the exhausted block must lower to a running segment");
    h.start().await;

    // The victim fires once the holder's block is provably holding the
    // datasource pool's single connection.
    let victim_attempt = async {
        wait_until(
            "t626_p5_hold statement active in pg_stat_activity",
            Duration::from_secs(10),
            Duration::from_millis(10),
            || {
                let observer = observer.clone();
                async move {
                    let active: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM pg_stat_activity \
                         WHERE state = 'active' \
                           AND query LIKE '%t626_p5_hold%'",
                    )
                    .fetch_one(&observer)
                    .await
                    .map_err(|error| error.to_string())?;
                    Ok(active > 0)
                }
            },
        )
        .await
        .expect("the holding block never became active");

        let started = std::time::Instant::now();
        let outcome = support::send_to_direct(&h, "direct:victim", exchange()).await;
        (started.elapsed(), outcome)
    };

    let (holder_outcome, (elapsed, victim_outcome)) = tokio::join!(
        support::send_to_direct(&h, "direct:hold", exchange()),
        victim_attempt,
    );
    holder_outcome.expect("the holding block commits on the pool's only connection");
    victim_outcome.expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the exhausted block must produce exactly one dead letter"
    );
    match &letters[0].error {
        Some(CamelError::Transaction(TransactionError::PoolExhausted {
            datasource,
            max_connections,
            waited_ms,
        })) => {
            assert_eq!(datasource, DS, "PoolExhausted names the datasource");
            assert_eq!(*max_connections, 1, "PoolExhausted names the pool size");
            assert!(
                (250..=5_000).contains(waited_ms),
                "waited_ms measures the 300 ms acquire bound: {waited_ms}"
            );
        }
        other => panic!("expected typed PoolExhausted, got {other:?}"),
    }
    assert!(
        elapsed >= ACQUIRE_BOUND,
        "the block must wait out the acquire bound, took {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "exhaustion must be bounded by the acquire deadline, took {elapsed:?}"
    );

    assert_eq!(
        table_count(&pool, "t626_p5_rows").await,
        0,
        "the exhausted block must write nothing"
    );
    assert_eq!(
        scalar_i64(&pool, "SELECT 1").await,
        1,
        "the pool stays usable after the typed exhaustion"
    );

    h.stop().await;
}

/// P6 (probe digest: `try_lock` on a held slot never succeeds — 200 contended
/// rounds, no await, no hang) — slot tier over the REAL `SqlTxSession` and the
/// REAL joined producer.
///
/// Route tier cannot create this contention: a parallel split inside a block
/// is rejected at load, so the second admission is driven here. The slot is
/// held by a genuinely running statement (its first poll acquires the slot and
/// the statement stays in flight), and the concurrent admission is an actual
/// joined `lend` through the producer. `SqlTxSession::lend` itself is
/// crate-private to `camel-component-sql`, so the producer's join branch is
/// the only reachable lend caller; its admission (`try_lock` → typed `Busy`)
/// is the same one `begin` uses, and `camel-component-sql` pins the direct
/// variant in `lend_busy_when_slot_held`.
#[tokio::test(flavor = "multi_thread")]
async fn pg_p6_try_lock_fails_fast() {
    const ROUNDS: usize = 200;
    const SCOPE: u64 = 626;

    let (h, pool) = boot_transacted_harness().await;
    let producer = joined_producer(
        &h,
        "sql:select 1 as one?datasource=pg&transactionMode=Managed",
    )
    .await;

    let session = Arc::new(
        SqlTxSession::open_on_pool(
            DS,
            &pool,
            tokio::time::Instant::now() + BLOCK_DEADLINE,
            ACQUIRE,
        )
        .await
        .expect("session opens"),
    );

    for round in 0..ROUNDS {
        let holder = session.exec_statement_for_test("SELECT pg_sleep(0.01) /* t626_p6_hold */");
        tokio::pin!(holder);
        assert!(
            poll_once_pending(&mut holder.as_mut()),
            "round {round}: the slot holder must still be pending after its first poll"
        );

        let block = BlockSession::new(
            DS,
            JoinScope::new(SCOPE),
            Arc::clone(&session) as Arc<dyn TransactionSession>,
        );
        let admitted = std::time::Instant::now();
        let error = joined_call(block, JoinScope::new(SCOPE), producer.clone())
            .await
            .expect_err("a lend on a held slot must fail typed, never await");
        assert!(
            matches!(&error, CamelError::Transaction(TransactionError::Busy { datasource })
                if datasource == DS),
            "round {round}: expected typed Busy naming the datasource, got {error:?}"
        );
        assert!(
            admitted.elapsed() < Duration::from_millis(50),
            "round {round}: Busy is decided by try_lock, never by awaiting the slot \
             (took {:?})",
            admitted.elapsed()
        );

        // Release the slot deterministically: awaiting the holder lets the
        // server finish the statement, so the next round starts from a clean
        // connection.
        holder
            .await
            .unwrap_or_else(|error| panic!("round {round}: the slot holder failed: {error}"));
    }

    assert_eq!(
        scalar_i64(&pool, "SELECT 1").await,
        1,
        "the pool stays usable after {ROUNDS} contended admissions"
    );
    drop(session);

    h.stop().await;
}

/// Block body for [`pg_lend_dropped_mid_statement_marks_rollback_only`]: two
/// REAL joined lends through `sql:` producers — one acknowledged, one dropped
/// mid-statement by the lend bound — with the session's `rollback_only` flag
/// sampled around them.
#[derive(Clone)]
struct DroppedLendBody {
    insert: BoxProcessor,
    sleep: BoxProcessor,
    lend_bound: Duration,
    after_ack: Arc<StdMutex<Option<bool>>>,
    after_drop: Arc<StdMutex<Option<bool>>>,
    second_lend: Arc<StdMutex<Option<CamelError>>>,
}

impl OutcomePipeline for DroppedLendBody {
    fn clone_box(&self) -> Box<dyn OutcomePipeline> {
        Box::new(self.clone())
    }

    fn run<'a>(
        &'a mut self,
        exchange: Exchange,
    ) -> Pin<Box<dyn Future<Output = PipelineOutcome> + Send + 'a>> {
        Box::pin(async move {
            let block = current_block_session()
                .expect("a transacted body always runs inside a BLOCK_SESSION scope");
            let session = block.session();
            let scope = block.scope();

            // Lend 1 (acknowledged): the INSERT runs on the block's own
            // connection through the producer's join branch. An acknowledged
            // lend must leave the flag clear.
            joined_call(block.clone(), scope, self.insert.clone())
                .await
                .expect("the acknowledged joined lend runs on the block session");
            *self
                .after_ack
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(session.is_rollback_only());

            // Lend 2: the statement is still running when the bound fires, so
            // the lend future (and its `LendGuard`) is dropped mid-statement —
            // the fail-closed drop-guard path.
            let dropped = tokio::time::timeout(
                self.lend_bound,
                joined_call(block.clone(), scope, self.sleep.clone()),
            )
            .await;
            assert!(
                dropped.is_err(),
                "the lend bound must drop the joined statement future mid-statement"
            );
            *self
                .after_drop
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(session.is_rollback_only());

            // Lend 3: the canonical admission rejection — no further joined
            // SQL once the block is rollback-only, decided before any I/O.
            let second = joined_call(block, scope, self.insert.clone()).await;
            *self
                .second_lend
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some(second.expect_err("a rollback-only session rejects the joined lend"));

            PipelineOutcome::Completed(exchange)
        })
    }
}

/// A lend future dropped mid-statement must mark the session `rollback_only`
/// (STAGE-3 obligation from the plan bless): the `LendGuard` is a drop guard,
/// and an unknown statement outcome is exactly the case where the block must
/// roll back rather than commit.
///
/// Real session over PG: lend 1 (INSERT) is acknowledged and leaves the flag
/// clear; lend 2 (`pg_sleep`) is dropped by a 100 ms bound while the statement
/// is still running; lend 3 (the same INSERT) is then rejected as
/// `SessionAborted` before any I/O. The block finishes `Ok`, so the segment's
/// rollback-only rule is what turns it into a typed `AbortedByHandledError`
/// and rolls the acknowledged INSERT back — no row persists.
#[tokio::test(flavor = "multi_thread")]
async fn pg_lend_dropped_mid_statement_marks_rollback_only() {
    const LEND_BOUND: Duration = Duration::from_millis(100);

    let (h, pool) = boot_transacted_harness().await;
    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_lend_rows CASCADE",
            "CREATE TABLE t626_lend_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let insert = joined_producer(
        &h,
        "sql:insert into t626_lend_rows (note) values ('dropped')\
         ?datasource=pg&transactionMode=Managed",
    )
    .await;
    // Longer than the lend bound, so the future is provably dropped while the
    // statement is still running on the server.
    let sleep = joined_producer(
        &h,
        "sql:select pg_sleep(0.3) /* t626_lend_dropped */\
         ?datasource=pg&transactionMode=Managed",
    )
    .await;

    let after_ack = Arc::new(StdMutex::new(None::<bool>));
    let after_drop = Arc::new(StdMutex::new(None::<bool>));
    let second_lend = Arc::new(StdMutex::new(None::<CamelError>));

    let mut segment = segment(
        &pool,
        ACQUIRE,
        DroppedLendBody {
            insert,
            sleep,
            lend_bound: LEND_BOUND,
            after_ack: Arc::clone(&after_ack),
            after_drop: Arc::clone(&after_drop),
            second_lend: Arc::clone(&second_lend),
        },
    );
    let outcome = segment.run(exchange()).await;

    assert_eq!(
        *after_ack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(false),
        "an acknowledged joined lend must not mark the session rollback-only"
    );
    assert_eq!(
        *after_drop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(true),
        "a lend future dropped mid-statement must mark the session rollback-only"
    );
    let second = second_lend
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("the body must attempt a third joined lend");
    assert!(
        matches!(
            &second,
            CamelError::Transaction(TransactionError::SessionAborted { datasource })
                if datasource == DS
        ),
        "the rollback-only session must reject further joined SQL as SessionAborted, \
         got {second:?}"
    );

    match outcome {
        PipelineOutcome::Failed(CamelError::Transaction(
            TransactionError::AbortedByHandledError { datasource },
        )) => assert_eq!(
            datasource, DS,
            "the rollback-only block fails typed as AbortedByHandledError"
        ),
        other => panic!("expected typed AbortedByHandledError, got {other:?}"),
    }

    assert_eq!(
        table_count(&pool, "t626_lend_rows").await,
        0,
        "the acknowledged INSERT is rolled back with the rollback-only block"
    );

    h.stop().await;
}

// ── Task 2.3 route-tier fixtures ─────────────────────────────────────────

/// Route twin of [`route_transacted_block_commits`]: the same outbox shape,
/// but the second joined step (the outbox INSERT) violates its primary key.
/// The block fails and NEITHER write persists — the joined UPDATE of the
/// seeded order row is reverted together with the failing INSERT.
#[tokio::test(flavor = "multi_thread")]
async fn route_transacted_block_rolls_back_all_steps() {
    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_rb_messages CASCADE",
            "DROP TABLE IF EXISTS t626_rb_orders CASCADE",
            "CREATE TABLE t626_rb_orders (id BIGINT PRIMARY KEY, status TEXT NOT NULL)",
            "CREATE TABLE t626_rb_messages (\
                 id BIGINT PRIMARY KEY, order_id BIGINT NOT NULL, note TEXT)",
            "INSERT INTO t626_rb_orders (id, status) VALUES (1, 'pending')",
            "INSERT INTO t626_rb_messages (id, order_id, note) VALUES (1, 1, 'seeded')",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-rb-route")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:update t626_rb_orders set status = 'committed' \
                     where id = 1?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                // Duplicate primary key: this joined step fails inside the
                // block AFTER the UPDATE already ran on the same session.
                BuilderStep::To(
                    "sql:insert into t626_rb_messages (id, order_id, note) \
                     values (1, 1, 'duplicate')?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    support::send_to_direct(&h, "direct:start", exchange())
        .await
        .expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the failed joined step must produce exactly one dead letter"
    );
    let error = letters[0]
        .error
        .as_ref()
        .expect("the dead letter must carry the joined step's error");
    let text = format!("{error}");
    assert!(
        text.contains("duplicate key"),
        "the dead letter carries the rejected INSERT's reason: {text}"
    );

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_rb_orders WHERE status = 'committed'",
        )
        .await,
        0,
        "the first joined step's UPDATE must be rolled back with the block"
    );
    assert_eq!(
        table_count(&pool, "t626_rb_messages").await,
        1,
        "only the pre-seeded message row survives; the block's INSERT never persists"
    );

    h.stop().await;
}

/// Route realization of probe P2
/// (`route_transacted_block_commit_uncertain_is_fatal`): a deferred constraint
/// trigger calls `pg_terminate_backend(pg_backend_pid())` inside COMMIT, so the
/// joined INSERT's acknowledgment is lost (`FATAL 57P01`).
///
/// The route's error SURFACE in this harness is the dead-letter channel. It
/// carries the typed `CommitUncertain`, and neither the error text nor the
/// logs emitted while the exchange runs may claim a rollback.
#[tokio::test(flavor = "multi_thread")]
async fn route_transacted_block_commit_uncertain_is_fatal() {
    // The deferred-trigger DDL overlaps the other P1/P2 fixtures.
    let _serial = hold_deferred_fk_lock().await;
    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_uncertain_rows CASCADE",
            "DROP FUNCTION IF EXISTS t626_uncertain_kill_fn() CASCADE",
            "CREATE TABLE t626_uncertain_rows (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE OR REPLACE FUNCTION t626_uncertain_kill_fn() RETURNS trigger \
             LANGUAGE plpgsql AS $$ \
             BEGIN \
                 PERFORM pg_terminate_backend(pg_backend_pid()); \
                 RETURN NEW; \
             END $$",
            "CREATE CONSTRAINT TRIGGER t626_uncertain_kill_trg \
             AFTER INSERT ON t626_uncertain_rows \
             DEFERRABLE INITIALLY DEFERRED \
             FOR EACH ROW EXECUTE FUNCTION t626_uncertain_kill_fn()",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-uncertain-route")
        .transacted(
            DS,
            [BuilderStep::To(
                "sql:insert into t626_uncertain_rows (note) values ('uncertain')\
                 ?datasource=pg&transactionMode=Managed"
                    .to_string(),
            )],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    // The subscriber is installed at harness boot (`install_drivers`), before
    // any fixture reaches the finalization callsites, so the thread-local
    // capture below cannot be defeated by a process-wide `Interest::never`.
    let (sent, logs) = capture_logs_async(async {
        tracing::warn!("sqltrans uncertain fixture: log capture probe");
        support::send_to_direct(&h, "direct:start", exchange()).await
    })
    .await;
    sent.expect("a failed block is dead-lettered by the harness error handler");
    assert!(
        logs.contains("log capture probe"),
        "the log capture must be active for the rollback-claim assertion"
    );

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the lost COMMIT acknowledgment must produce exactly one dead letter"
    );
    let error = letters[0]
        .error
        .as_ref()
        .expect("the dead letter must carry the finalization error");
    assert!(
        matches!(
            error,
            CamelError::Transaction(TransactionError::CommitUncertain { datasource })
                if datasource == DS
        ),
        "expected typed CommitUncertain naming the datasource, got {error:?}"
    );
    let text = format!("{error}");
    assert!(
        text.contains("uncertain"),
        "the route error must report the uncertainty: {text}"
    );
    for (label, text) in [("error", text.as_str()), ("logs", logs.as_str())] {
        assert!(
            !text.to_lowercase().contains("rolled back"),
            "the {label} must never claim a rollback: {text}"
        );
    }

    assert_eq!(
        table_count(&pool, "t626_uncertain_rows").await,
        0,
        "the commit aborted with the backend, so no row persists"
    );

    h.stop().await;
}

/// A sequential split expression yielding exactly one fragment: the fragment
/// pipeline runs once, on a clone of the exchange.
fn one_fragment() -> SplitExpression {
    Arc::new(|exchange: &Exchange| Ok(vec![exchange.clone()]))
}

/// `route_transacted_block_bakes_join_scope`: lexical baking at route level.
///
/// The block holds an inner joined INSERT, a sequential-split fragment that is
/// itself a joined step, and a `direct:` callee whose target writes on the same
/// datasource OUTSIDE any block. Two facts pin the lexical boundary:
///
/// - the fragment's `INSERT ... SELECT` can only produce a row by observing the
///   block's UNCOMMITTED INSERT (same session, same transaction);
/// - on a forced failure BOTH in-block writes roll back while the callee's write
///   — compiled outside the block, so it never joins — persists.
///
/// A clean variant follows the failing one: the fragment row it leaves behind
/// is the same-transaction proof, because the block's own INSERT is invisible
/// outside its transaction.
#[tokio::test(flavor = "multi_thread")]
async fn route_transacted_block_bakes_join_scope() {
    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_bake_callee CASCADE",
            "DROP TABLE IF EXISTS t626_bake_fragment CASCADE",
            "DROP TABLE IF EXISTS t626_bake_main CASCADE",
            "DROP TABLE IF EXISTS t626_bake_guard CASCADE",
            "CREATE TABLE t626_bake_main (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE TABLE t626_bake_fragment (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE TABLE t626_bake_callee (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE TABLE t626_bake_guard (id BIGINT PRIMARY KEY)",
            "INSERT INTO t626_bake_guard (id) VALUES (1)",
        ],
    )
    .await;

    // Compiled OUTSIDE any block: even when `direct:` runs it on the block's
    // task, this target keeps the pool path — the lexical-baking point.
    let callee = RouteBuilder::from("direct:bake-callee")
        .route_id("t626-bake-callee")
        .to("sql:insert into t626_bake_callee (note) values ('callee')?datasource=pg")
        .build()
        .expect("callee route builds");

    let block_steps = |fail: bool| {
        let mut steps = vec![
            BuilderStep::To(
                "sql:insert into t626_bake_main (note) values ('block')\
                 ?datasource=pg&transactionMode=Managed"
                    .to_string(),
            ),
            // The fragment step joins the block: its INSERT ... SELECT can
            // only produce a row by seeing the block's UNCOMMITTED INSERT.
            BuilderStep::Split {
                config: SplitterConfig::new(one_fragment()),
                steps: vec![BuilderStep::To(
                    "sql:insert into t626_bake_fragment (note) \
                     select note from t626_bake_main where note = 'block'\
                     ?datasource=pg&transactionMode=Managed"
                        .to_string(),
                )],
            },
            // Out-of-block write: `direct:` does not inherit the baked scope,
            // so the target commits on its own pool connection.
            BuilderStep::To("direct:bake-callee".to_string()),
        ];
        if fail {
            // Joined step violating a pre-seeded UNIQUE key.
            steps.push(BuilderStep::To(
                "sql:insert into t626_bake_guard (id) values (1)\
                 ?datasource=pg&transactionMode=Managed"
                    .to_string(),
            ));
        }
        steps
    };

    let failing = RouteBuilder::from("direct:start")
        .route_id("t626-bake-failing")
        .transacted(DS, block_steps(true))
        .build()
        .expect("failing route builds");
    let succeeding = RouteBuilder::from("direct:bake-ok")
        .route_id("t626-bake-succeeding")
        .transacted(DS, block_steps(false))
        .build()
        .expect("succeeding route builds");

    h.add_route(callee).await.expect("the callee must lower");
    h.add_route(failing)
        .await
        .expect("the failing block must lower to a running segment");
    h.add_route(succeeding)
        .await
        .expect("the succeeding block must lower to a running segment");
    h.start().await;

    support::send_to_direct(&h, "direct:start", exchange())
        .await
        .expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the forced failure must produce exactly one dead letter"
    );
    let error = letters[0]
        .error
        .as_ref()
        .expect("the dead letter must carry the forced failure");
    let text = format!("{error}");
    assert!(
        text.contains("duplicate key"),
        "the forced failure is the guard's unique violation: {text}"
    );

    assert_eq!(
        table_count(&pool, "t626_bake_main").await,
        0,
        "the block's own joined INSERT must roll back"
    );
    assert_eq!(
        table_count(&pool, "t626_bake_fragment").await,
        0,
        "the split fragment's joined INSERT must roll back with the block"
    );
    assert_eq!(
        table_count(&pool, "t626_bake_callee").await,
        1,
        "the direct callee writes OUTSIDE the block, so its row survives the rollback"
    );

    // Clean variant: the fragment row proves the same-transaction visibility.
    run_sql(&pool, "DELETE FROM t626_bake_callee").await;
    support::send_to_direct(&h, "direct:bake-ok", exchange())
        .await
        .expect("the clean block commits");
    assert_eq!(
        table_count(&pool, "t626_bake_main").await,
        1,
        "the clean block commits its own joined INSERT"
    );
    assert_eq!(
        table_count(&pool, "t626_bake_fragment").await,
        1,
        "the fragment's INSERT ... SELECT observed the block's UNCOMMITTED INSERT: \
         the fragment step shares the block transaction"
    );
    assert_eq!(
        table_count(&pool, "t626_bake_callee").await,
        1,
        "the direct callee writes outside the block on both variants"
    );
    assert_eq!(
        dead_letter_exchanges(&h).await.len(),
        1,
        "the clean variant adds no dead letter"
    );

    h.stop().await;
}

/// `route_transacted_block_joined_batch_atomic` (STAGE-3 obligation from the
/// plan bless): a joined batch step runs on the block's own transaction, so a
/// successful batch must NOT commit the block mid-route.
///
/// Failing variant: marker INSERT (joined) -> joined batch INSERT of three
/// rows (succeeds) -> forced-fail guard INSERT. The block rolls back and ZERO
/// rows persist in any table. Clean variant: the same shape without the guard
/// step persists the marker and all three batch rows.
#[tokio::test(flavor = "multi_thread")]
async fn route_transacted_block_joined_batch_atomic() {
    const BATCH_URI: &str = "sql:insert into t626_batch_rows (v) values (#)\
                             ?datasource=pg&transactionMode=Managed&batch=true";
    // `noop=true` keeps the batch body intact across the marker INSERT.
    const MARKER_URI: &str = "sql:insert into t626_batch_marker (note) values ('marker')\
                              ?datasource=pg&transactionMode=Managed&noop=true";
    const GUARD_URI: &str = "sql:insert into t626_batch_guard (id) values (1)\
                             ?datasource=pg&transactionMode=Managed";

    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_batch_guard CASCADE",
            "DROP TABLE IF EXISTS t626_batch_rows CASCADE",
            "DROP TABLE IF EXISTS t626_batch_marker CASCADE",
            "CREATE TABLE t626_batch_marker (id SERIAL PRIMARY KEY, note TEXT)",
            "CREATE TABLE t626_batch_rows (id SERIAL PRIMARY KEY, v INTEGER)",
            "CREATE TABLE t626_batch_guard (id BIGINT PRIMARY KEY)",
            "INSERT INTO t626_batch_guard (id) VALUES (1)",
        ],
    )
    .await;

    let failing = RouteBuilder::from("direct:batch-fail")
        .route_id("t626-batch-failing")
        .transacted(
            DS,
            [
                BuilderStep::To(MARKER_URI.to_string()),
                BuilderStep::To(BATCH_URI.to_string()),
                BuilderStep::To(GUARD_URI.to_string()),
            ],
        )
        .build()
        .expect("failing batch route builds");
    let succeeding = RouteBuilder::from("direct:batch-ok")
        .route_id("t626-batch-succeeding")
        .transacted(
            DS,
            [
                BuilderStep::To(MARKER_URI.to_string()),
                BuilderStep::To(BATCH_URI.to_string()),
            ],
        )
        .build()
        .expect("succeeding batch route builds");

    h.add_route(failing)
        .await
        .expect("the failing batch block must lower to a running segment");
    h.add_route(succeeding)
        .await
        .expect("the succeeding batch block must lower to a running segment");
    h.start().await;

    let mut batch_exchange = exchange();
    batch_exchange.input.body = Body::Json(serde_json::json!([[1], [2], [3]]));

    support::send_to_direct(&h, "direct:batch-fail", batch_exchange.clone())
        .await
        .expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the forced failure must produce exactly one dead letter"
    );
    let error = letters[0]
        .error
        .as_ref()
        .expect("the dead letter must carry the forced failure");
    let text = format!("{error}");
    assert!(
        text.contains("duplicate key"),
        "the forced failure is the guard's unique violation: {text}"
    );

    assert_eq!(
        table_count(&pool, "t626_batch_marker").await,
        0,
        "the joined marker INSERT must roll back: the batch did not commit the block"
    );
    assert_eq!(
        table_count(&pool, "t626_batch_rows").await,
        0,
        "the successful joined batch must not commit the block mid-route"
    );
    assert_eq!(
        table_count(&pool, "t626_batch_guard").await,
        1,
        "only the pre-seeded guard row remains"
    );

    support::send_to_direct(&h, "direct:batch-ok", batch_exchange)
        .await
        .expect("the clean batch block commits");
    assert_eq!(
        table_count(&pool, "t626_batch_marker").await,
        1,
        "the clean variant commits the marker INSERT"
    );
    assert_eq!(
        table_count(&pool, "t626_batch_rows").await,
        3,
        "the clean variant commits all three batch rows"
    );
    assert_eq!(
        dead_letter_exchanges(&h).await.len(),
        1,
        "the clean batch variant adds no dead letter"
    );

    h.stop().await;
}

/// `route_transacted_block_borrows_producer_session`: every joined step of a
/// block borrows the session's ONE connection.
///
/// `max_connections=1` makes the proof airtight: a second checkout would block
/// forever, so bounded completion is itself the no-deadlock proof. The second
/// joined SELECT reads the first joined INSERT's UNCOMMITTED write (only
/// possible on the block's own connection), and a `pg_stat_activity` probe
/// counts DISTINCT backends serving the block's statements while it runs —
/// bounded to exactly one.
#[tokio::test(flavor = "multi_thread")]
async fn route_transacted_block_borrows_producer_session() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;
    // Separate pool: the datasource pool's only connection is the block's.
    let observer = new_pool(pg_url().await, 2, ACQUIRE).await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_borrow_rows CASCADE",
            "CREATE TABLE t626_borrow_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-borrow-route")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:insert into t626_borrow_rows (note) values ('first')\
                     ?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                // Holds the block's one connection open long enough for the
                // observer to count the backends serving the block.
                BuilderStep::To(
                    "sql:select pg_backend_pid() as pid from pg_sleep(0.5) \
                     /* t626_borrow_marker */?datasource=pg&transactionMode=Managed&outputType=SelectOne"
                        .to_string(),
                ),
                // Reads the FIRST step's uncommitted write.
                BuilderStep::To(
                    "sql:select count(*) as c from t626_borrow_rows \
                     where note = 'first'?datasource=pg&transactionMode=Managed&outputType=SelectOne"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    let observed_backends = Arc::new(StdMutex::new(None::<i64>));
    let observer_task = tokio::spawn({
        let observer = observer.clone();
        let observed = Arc::clone(&observed_backends);
        async move {
            wait_until(
                "t626_borrow_marker active in pg_stat_activity",
                Duration::from_secs(10),
                Duration::from_millis(10),
                || {
                    let observer = observer.clone();
                    async move {
                        // `pid <> pg_backend_pid()` keeps the observer's own
                        // query (whose text carries the marker literal) out of
                        // the count.
                        let active: i64 = sqlx::query_scalar(
                            "SELECT COUNT(*) FROM pg_stat_activity \
                             WHERE state = 'active' \
                               AND query LIKE '%t626_borrow_marker%' \
                               AND pid <> pg_backend_pid()",
                        )
                        .fetch_one(&observer)
                        .await
                        .map_err(|error| error.to_string())?;
                        Ok(active > 0)
                    }
                },
            )
            .await?;

            let backends: i64 = sqlx::query_scalar(
                "SELECT COUNT(DISTINCT pid) FROM pg_stat_activity \
                 WHERE state = 'active' \
                   AND query LIKE '%t626_borrow_marker%' \
                   AND pid <> pg_backend_pid()",
            )
            .fetch_one(&observer)
            .await
            .map_err(|error| error.to_string())?;
            *observed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(backends);
            Ok::<(), String>(())
        }
    });

    let completed = tokio::time::timeout(
        Duration::from_secs(20),
        support::send_to_direct(&h, "direct:start", exchange()),
    )
    .await
    .expect("the block must not deadlock on the max_connections=1 pool")
    .expect("the block's COMMIT is acknowledged");

    tokio::time::timeout(Duration::from_secs(15), observer_task)
        .await // allow-test-wait: the observer task is bounded by its own wait_until deadline
        .expect("the backend observer must finish within its bound")
        .expect("the backend observer task must not panic")
        .expect("the backend observer must complete cleanly");

    let Body::Json(json) = &completed.input.body else {
        panic!(
            "the committed block must return the count select's row, got {:?}",
            completed.input.body
        );
    };
    assert_eq!(
        json.get("c").and_then(serde_json::Value::as_i64),
        Some(1),
        "the second joined step must read the first step's UNCOMMITTED write: {json}"
    );

    assert_eq!(
        *observed_backends
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        Some(1),
        "all of the block's joined statements must run on ONE backend"
    );

    assert_eq!(
        table_count(&pool, "t626_borrow_rows").await,
        1,
        "both joined steps ride the block's one connection and commit"
    );

    if let Some(error_ep) = h.mock().get_endpoint("error") {
        assert!(
            error_ep.get_received_exchanges().await.is_empty(),
            "the block commits, so nothing is dead-lettered"
        );
    }

    h.stop().await;
}

// ── Managed join integration (sql-managed-join task 6.1) ─────────────────

/// `managed_inside_transacted_block_joins_the_transaction`: the join
/// membership proof — `transactionMode=Managed` is what makes a step join,
/// so both writers of the outbox shape share the block's transaction.
///
/// Clean twin: the joined UPDATE and the joined outbox INSERT both commit.
/// Failing twin (same shape over its own tables): the outbox INSERT collides
/// with a pre-seeded primary key, so NEITHER write persists — the UPDATE is
/// reverted with the joined INSERT that failed after it.
#[tokio::test(flavor = "multi_thread")]
async fn managed_inside_transacted_block_joins_the_transaction() {
    let (h, pool) = boot_transacted_harness().await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_join_outbox CASCADE",
            "DROP TABLE IF EXISTS t626_join_orders CASCADE",
            "DROP TABLE IF EXISTS t626_join_rb_outbox CASCADE",
            "DROP TABLE IF EXISTS t626_join_rb_orders CASCADE",
            "CREATE TABLE t626_join_orders (id BIGINT PRIMARY KEY, status TEXT NOT NULL)",
            "CREATE TABLE t626_join_outbox (\
                 id BIGINT PRIMARY KEY, order_id BIGINT NOT NULL, note TEXT)",
            "CREATE TABLE t626_join_rb_orders (id BIGINT PRIMARY KEY, status TEXT NOT NULL)",
            "CREATE TABLE t626_join_rb_outbox (\
                 id BIGINT PRIMARY KEY, order_id BIGINT NOT NULL, note TEXT)",
            "INSERT INTO t626_join_orders (id, status) VALUES (1, 'pending')",
            "INSERT INTO t626_join_rb_orders (id, status) VALUES (1, 'pending')",
            // The pre-seeded row the failing twin's joined INSERT collides with.
            "INSERT INTO t626_join_rb_outbox (id, order_id, note) \
             VALUES (1, 1, 'seeded')",
        ],
    )
    .await;

    let clean = RouteBuilder::from("direct:join-ok")
        .route_id("t626-join-ok")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:update t626_join_orders set status = 'committed' \
                     where id = 1?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                BuilderStep::To(
                    "sql:insert into t626_join_outbox (id, order_id, note) \
                     values (1, 1, 'committed')?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("clean route builds");
    let failing = RouteBuilder::from("direct:join-fail")
        .route_id("t626-join-fail")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:update t626_join_rb_orders set status = 'committed' \
                     where id = 1?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                BuilderStep::To(
                    "sql:insert into t626_join_rb_outbox (id, order_id, note) \
                     values (1, 1, 'duplicate')?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("failing route builds");

    h.add_route(clean)
        .await
        .expect("the clean joined block must lower to a running segment");
    h.add_route(failing)
        .await
        .expect("the failing joined block must lower to a running segment");
    h.start().await;

    tokio::time::timeout(
        Duration::from_secs(20),
        support::send_to_direct(&h, "direct:join-ok", exchange()),
    )
    .await
    .expect("the clean joined block must not deadlock")
    .expect("the clean joined block commits");

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_join_orders WHERE status = 'committed'",
        )
        .await,
        1,
        "the clean twin commits the joined UPDATE"
    );
    assert_eq!(
        table_count(&pool, "t626_join_outbox").await,
        1,
        "the clean twin commits the joined outbox INSERT"
    );

    tokio::time::timeout(
        Duration::from_secs(20),
        support::send_to_direct(&h, "direct:join-fail", exchange()),
    )
    .await
    .expect("the failing joined block must not deadlock")
    .expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the failing joined step must produce exactly one dead letter"
    );
    let error = letters[0]
        .error
        .as_ref()
        .expect("the dead letter must carry the joined step's error");
    let text = format!("{error}");
    assert!(
        text.contains("duplicate key"),
        "the dead letter carries the rejected INSERT's reason: {text}"
    );

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_join_rb_orders WHERE status = 'committed'",
        )
        .await,
        0,
        "the failing twin rolls the joined UPDATE back with the block"
    );
    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_join_rb_outbox WHERE note = 'duplicate'",
        )
        .await,
        0,
        "the joined INSERT that violated the key persists nothing"
    );
    assert_eq!(
        table_count(&pool, "t626_join_rb_outbox").await,
        1,
        "only the pre-seeded outbox row survives the failing twin"
    );

    h.stop().await;
}

/// `auto_inside_a_block_stays_autonomous`: `Auto` is autonomous everywhere —
/// inside a block it keeps the pool path and auto-commits on its own
/// connection, so its row survives the block's rollback while the joined
/// rows vanish.
///
/// Ordering matters: the `Auto` INSERT commits first, the first `Managed`
/// INSERT joins the block, and the second `Managed` INSERT violates the
/// seeded primary key. The `max_connections=2` pool leaves the block one
/// connection and the autonomous step the other.
#[tokio::test(flavor = "multi_thread")]
async fn auto_inside_a_block_stays_autonomous() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 2,
        ..HarnessPool::DEFAULT
    })
    .await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_autonomy_rows CASCADE",
            "CREATE TABLE t626_autonomy_rows (id BIGINT PRIMARY KEY, note TEXT NOT NULL)",
            "INSERT INTO t626_autonomy_rows (id, note) VALUES (1, 'seeded')",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-autonomy-route")
        .transacted(
            DS,
            [
                // Auto: no membership, so this runs on its own pool
                // connection and persists regardless of the block's fate.
                BuilderStep::To(
                    "sql:insert into t626_autonomy_rows (id, note) \
                     values (2, 'auto')?datasource=pg"
                        .to_string(),
                ),
                BuilderStep::To(
                    "sql:insert into t626_autonomy_rows (id, note) \
                     values (3, 'joined')?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                // Duplicate primary key: fails AFTER both earlier inserts.
                BuilderStep::To(
                    "sql:insert into t626_autonomy_rows (id, note) \
                     values (1, 'duplicate')?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    tokio::time::timeout(
        Duration::from_secs(20),
        support::send_to_direct(&h, "direct:start", exchange()),
    )
    .await
    .expect("the autonomous block must not deadlock")
    .expect("a failed block is dead-lettered by the harness error handler");

    let letters = dead_letter_exchanges(&h).await;
    assert_eq!(
        letters.len(),
        1,
        "the forced PK violation must produce exactly one dead letter"
    );
    let error = letters[0]
        .error
        .as_ref()
        .expect("the dead letter must carry the forced failure");
    let text = format!("{error}");
    assert!(
        text.contains("duplicate key"),
        "the forced failure is the duplicate key: {text}"
    );

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_autonomy_rows WHERE note = 'duplicate'",
        )
        .await,
        0,
        "the failing joined INSERT persists nothing"
    );
    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_autonomy_rows WHERE note = 'joined'",
        )
        .await,
        0,
        "the first joined INSERT is rolled back with the block"
    );
    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT COUNT(*) FROM t626_autonomy_rows WHERE note = 'auto'",
        )
        .await,
        1,
        "the Auto INSERT never joined: its own connection auto-committed it"
    );
    assert_eq!(
        table_count(&pool, "t626_autonomy_rows").await,
        2,
        "only the seeded and autonomous rows survive the block rollback"
    );

    h.stop().await;
}

/// `managed_producer_uses_the_joined_handle`: on a `max_connections=1`
/// datasource the block's `Managed` INSERT and the following `Managed` SELECT
/// both ride the session's ONE connection — bounded completion is the
/// no-deadlock proof, and the SELECT observing the INSERT's UNCOMMITTED row
/// is the same-transaction proof.
#[tokio::test(flavor = "multi_thread")]
async fn managed_producer_uses_the_joined_handle() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS t626_handle_rows CASCADE",
            "CREATE TABLE t626_handle_rows (id SERIAL PRIMARY KEY, note TEXT NOT NULL)",
        ],
    )
    .await;

    let route = RouteBuilder::from("direct:start")
        .route_id("t626-handle-route")
        .transacted(
            DS,
            [
                BuilderStep::To(
                    "sql:insert into t626_handle_rows (note) values ('joined')\
                     ?datasource=pg&transactionMode=Managed"
                        .to_string(),
                ),
                // Reads the INSERT's uncommitted row: only the block's own
                // connection can see it.
                BuilderStep::To(
                    "sql:select count(*) as c from t626_handle_rows \
                     where note = 'joined'?datasource=pg&transactionMode=Managed&outputType=SelectOne"
                        .to_string(),
                ),
            ],
        )
        .build()
        .expect("route builds");
    h.add_route(route)
        .await
        .expect("the transacted block must lower to a running segment");
    h.start().await;

    let completed = tokio::time::timeout(
        Duration::from_secs(20),
        support::send_to_direct(&h, "direct:start", exchange()),
    )
    .await
    .expect("the block must not deadlock on the max_connections=1 pool")
    .expect("the block's COMMIT is acknowledged");

    let Body::Json(json) = &completed.input.body else {
        panic!(
            "the committed block must return the count select's row, got {:?}",
            completed.input.body
        );
    };
    assert_eq!(
        json.get("c").and_then(serde_json::Value::as_i64),
        Some(1),
        "the joined SELECT must observe the joined INSERT's UNCOMMITTED row: {json}"
    );

    assert_eq!(
        table_count(&pool, "t626_handle_rows").await,
        1,
        "the joined INSERT commits with the block"
    );

    if let Some(error_ep) = h.mock().get_endpoint("error") {
        assert!(
            error_ep.get_received_exchanges().await.is_empty(),
            "the block commits, so nothing is dead-lettered"
        );
    }

    h.stop().await;
}

// ── Cancellation re-pool windows (sql-cancel-repool task 1.1) ─────────────

/// Builds the REAL single-mode (`Auto`) `sql:` producer for `uri` exactly as
/// the route compiler does — same construction as [`joined_producer`] — but
/// for POOL-PATH calls: no block session is installed on the calling task, so
/// `SqlProducer::call` takes the pool branch (acquire → statement → cleanup)
/// instead of the joined lend.
async fn auto_producer(h: &CamelTestContext, uri: &str) -> BoxProcessor {
    let ctx = h.ctx().lock().await; // allow-test-wait: harness ctx mutex test-owned and uncontended in-test
    let producer_ctx = ctx.producer_context();
    let component = ctx
        .registry()
        .get("sql")
        .expect("the harness registers the sql component");
    let endpoint = component
        .create_endpoint(uri, &*ctx)
        .unwrap_or_else(|error| panic!("sql endpoint for {uri}: {error}"));
    endpoint
        .create_producer(support::test_rt(), &producer_ctx)
        .unwrap_or_else(|error| panic!("sql producer for {uri}: {error}"))
}

/// `true` when another session is queued (ungranted) on advisory lock `key`.
///
/// `pg_locks` is cluster-wide, so `observer` MUST be an independent pool: the
/// harness pool's sole connection is the parked call itself, and observing
/// through it would self-deadlock.
async fn advisory_waiter_waiting(observer: &AnyPool, key: i64) -> Result<bool, String> {
    let queued = scalar_i64(
        observer,
        &format!(
            "SELECT count(*) FROM pg_catalog.pg_locks \
             WHERE locktype='advisory' AND objid={key} AND granted=false"
        ),
    )
    .await;
    Ok(queued == 1)
}

/// Window 1: cancellation lands AFTER the pool acquire and BEFORE the cleanup
/// path starts. The discard guard must already be armed at the acquire, so the
/// cancelled call's connection is discarded — never re-pooled carrying its
/// session state (the `camel.m638` GUC marker) and its granted advisory lock.
///
/// The fence session holds advisory lock `638001`, so the producer's statement
/// parks AFTER its acquire; the `FROM` subquery sets the marker before the
/// target-list lock blocks, which makes the parking point a proven
/// past-acquire point. The lock-queue barrier is observed through a THIRD,
/// independent pool.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_between_acquire_and_cleanup_discards_the_connection() {
    let url = pg_url().await;
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    // Fence: a separate pool whose one session holds the advisory lock.
    let fence = new_pool(url, 1, ACQUIRE).await;
    let mut fence_conn = acquire_conn(&fence).await;
    sqlx::query("SELECT pg_catalog.pg_advisory_lock(638001)")
        .execute(&mut *fence_conn)
        .await
        .expect("the fence session takes the advisory lock");

    // Observer: a separate pool again — `pg_locks` is cluster-wide, and the
    // harness pool's sole connection is the parked call.
    let observer = new_pool(url, 1, ACQUIRE).await;

    let producer = auto_producer(
        &h,
        "sql:SELECT pg_catalog.pg_advisory_lock(638001) \
         FROM (SELECT pg_catalog.set_config('camel.m638', 'armed', false)) s\
         ?datasource=pg",
    )
    .await;

    let handle = tokio::spawn(async move { producer.oneshot(exchange()).await });

    wait_until(
        "window-1 statement parked on the fence lock",
        Duration::from_secs(10),
        Duration::from_millis(10),
        || async { advisory_waiter_waiting(&observer, 638001).await },
    )
    .await // allow-test-wait: server-truth barrier — the call is provably past acquire with the marker set and the statement in flight
    .expect("the window-1 statement never parked on the fence lock");

    // The cancelled statement's true backend PID, observed before cancellation.
    let waiter_pid: i32 = sqlx::query_scalar(
        "SELECT pid FROM pg_catalog.pg_locks \
         WHERE locktype='advisory' AND objid=638001 AND granted=false",
    )
    .fetch_one(&observer)
    .await
    .expect("the queued waiter's backend pid");

    handle.abort();
    let join_error = tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("the aborted window-1 call must finish promptly")
        .expect_err("an aborted call must report a JoinError");
    assert!(
        join_error.is_cancelled(),
        "the window-1 call must be reported as cancelled, got {join_error:?}"
    );

    // Captured before any borrow: the leak discriminator (0 after the fix,
    // 1 while the cancelled connection is re-pooled).
    let size_at_cancel = pool.size();

    // Release the fence BEFORE borrowing: today's re-pooled zombie is queued on
    // this lock, so releasing lets it complete instead of deadlocking the
    // borrower's ping.
    sqlx::query("SELECT pg_catalog.pg_advisory_unlock(638001)")
        .execute(&mut *fence_conn)
        .await
        .expect("the fence session releases the advisory lock");
    drop(fence_conn);

    // Observe first, assert after: the red run must print the leak.
    let mut conn = acquire_conn(&pool).await;
    let marker: Option<String> =
        sqlx::query_scalar("SELECT pg_catalog.current_setting('camel.m638', true)")
            .fetch_one(&mut *conn)
            .await
            .expect("the session-marker probe on the borrowed connection");
    let own_locks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_catalog.pg_locks \
         WHERE locktype='advisory' AND objid=638001 AND granted AND pid=pg_backend_pid()",
    )
    .fetch_one(&mut *conn)
    .await
    .expect("the borrowed session's advisory-lock probe");
    let borrower_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await
        .expect("the borrower's backend pid");

    println!(
        "window-1 evidence: waiter_pid={waiter_pid} size_at_cancel={size_at_cancel} \
         marker={marker:?} own_locks={own_locks} borrower_pid={borrower_pid}"
    );

    assert_eq!(
        size_at_cancel, 0,
        "a cancelled pool-path call must discard its connection: the pool must \
         hold no connection after the abort (waiter_pid={waiter_pid}, \
         borrower_pid={borrower_pid}, marker={marker:?}, own_locks={own_locks})"
    );
    assert_eq!(
        marker, None,
        "the borrowed connection must carry no session state from the cancelled \
         call: `camel.m638` was `{marker:?}` (waiter_pid={waiter_pid}, \
         borrower_pid={borrower_pid})"
    );
    assert_eq!(
        own_locks, 0,
        "the borrowed session must hold no advisory lock granted to the \
         cancelled statement (waiter_pid={waiter_pid}, borrower_pid={borrower_pid})"
    );
    assert_ne!(
        borrower_pid, waiter_pid,
        "the cancelled statement's backend must be gone, not re-served to the \
         borrower (size_at_cancel={size_at_cancel}, marker={marker:?}, \
         own_locks={own_locks})"
    );
    drop(conn);
}

/// The arming point is the ACQUIRE, not the cleanup start: a call parked on
/// the acquire owns no connection, so dropping its future leaves nothing to
/// leak and the pool healthy.
#[tokio::test(flavor = "multi_thread")]
async fn guard_is_armed_from_acquire() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    // The fixture takes the pool's sole slot, so the producer's first poll can
    // only park on the acquire.
    let holder = acquire_conn(&pool).await;

    let producer = auto_producer(&h, "sql:SELECT 1?datasource=pg").await;
    let mut fut = Box::pin(producer.oneshot(exchange()));
    assert!(
        poll_once_pending(&mut fut.as_mut()),
        "the Auto call must park at the pool acquire while the sole slot is held"
    );

    drop(fut);
    drop(holder);

    drop(acquire_conn(&pool).await);
    run_sql(&pool, "SELECT 1").await;
}

/// Consumes the exchange's [`Body::Stream`] far enough to prove the stream is
/// live, then drops the boxed generator at its first yield point.
///
/// The drop cancels the `try_stream!` generator mid-iteration with the pooled
/// connection still held — the window-2 abandonment these fixtures pin. A
/// non-stream body, an `Err` first chunk, or an empty chunk panics: a silent
/// error would turn the leak assertion into a no-op.
async fn take_first_chunk_and_drop(exchange: &mut Exchange) {
    use futures::StreamExt;

    let stream_body = match std::mem::replace(&mut exchange.input.body, Body::Empty) {
        Body::Stream(stream_body) => stream_body,
        other => panic!("the StreamList producer must set a stream body, got {other:?}"),
    };

    // The stream is single-consumption: take the generator out so the bounded
    // `next()` below does not hold the mutex.
    let mut generator = {
        let mut slot = stream_body.stream.lock().await; // allow-test-wait: generator mutex test-owned, uncontended
        slot.take().expect("the stream body must carry a generator")
    };

    let first = tokio::time::timeout(Duration::from_secs(5), generator.next())
        .await
        .expect("the first stream chunk must arrive within the 5 s fixture bound")
        .expect("the stream must yield at least one chunk")
        .expect("the first stream chunk must be Ok");
    assert!(
        !first.is_empty(),
        "the first stream chunk must carry bytes, got an empty chunk"
    );

    // Dropping the generator here cancels the `try_stream!` mid-iteration.
    drop(generator);
}

/// Window 2: the consumer drops the `StreamBody` after the first chunk. The
/// lazy generator holds the pooled connection mid-iteration, so abandoning it
/// must discard that connection instead of returning it to the pool with its
/// open implicit transaction and its session GUC.
///
/// The `FROM` subquery sets `camel.m638` server-side on the first row fetch
/// (before the first yield), so a re-pooled connection serves the marker to
/// the next borrower. `pool.size()` is captured immediately after the
/// generator drop: on today's code the abandoned connection is re-pooled (1);
/// after the fix it is detached (0).
#[tokio::test(flavor = "multi_thread")]
async fn dropped_stream_body_does_not_re_pool_an_open_transaction() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    let producer = auto_producer(
        &h,
        "sql:SELECT pg_catalog.set_config('camel.m638', 'stream', false) \
         FROM generate_series(1, 100000)?datasource=pg&outputType=StreamList",
    )
    .await;

    // The stream is lazy: the call completes without borrowing a connection.
    let mut out = producer
        .oneshot(exchange())
        .await
        .expect("the lazy StreamList call completes");

    take_first_chunk_and_drop(&mut out).await;

    // Captured before any borrow: the leak discriminator (0 after the fix,
    // 1 while the abandoned connection is re-pooled).
    let size_at_cancel = pool.size();

    // Observe first, assert after: the red run must print the leak.
    let mut conn = acquire_conn(&pool).await;
    let marker: Option<String> =
        sqlx::query_scalar("SELECT pg_catalog.current_setting('camel.m638', true)")
            .fetch_one(&mut *conn)
            .await
            .expect("the session-marker probe on the borrowed connection");

    println!(
        "window-2 stream-abandonment evidence: size_at_cancel={size_at_cancel} \
         marker={marker:?}"
    );

    assert_eq!(
        size_at_cancel, 0,
        "an abandoned stream must not re-pool its connection: the pool held \
         {size_at_cancel} connection(s) right after the generator drop \
         (marker={marker:?})"
    );
    assert_eq!(
        marker, None,
        "the borrowed connection must carry no session state from the \
         abandoned stream: `camel.m638` was {marker:?} \
         (size_at_cancel={size_at_cancel})"
    );
    drop(conn);
}

/// Window 2, session-state proof: a stream abandoned mid-iteration left a TEMP
/// TABLE and an uncommitted implicit transaction on its connection. A healthy
/// discard retires the session, so the next borrower's probe of that table is
/// the undefined-table `42P01`; a re-pooled connection still sees it.
///
/// The UNCORRELATED scalar subquery is an InitPlan: `m638_probe_temp()` runs
/// exactly once. The per-row form would call it 100000 times, fail `42P07` on
/// the second row, and close the connection before the fixture could
/// reproduce the leak (measured in the plan-bless probe).
#[tokio::test(flavor = "multi_thread")]
async fn pool_connection_after_cancel_carries_no_session_state() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    run_ddl(
        &pool,
        &[
            "DROP FUNCTION IF EXISTS m638_probe_temp()",
            "CREATE FUNCTION m638_probe_temp() RETURNS int AS $$ \
             BEGIN \
                 CREATE TEMP TABLE m638_probe_table (v int); \
                 INSERT INTO m638_probe_table VALUES (42); \
                 RETURN 1; \
             END \
             $$ LANGUAGE plpgsql",
        ],
    )
    .await;

    let producer = auto_producer(
        &h,
        "sql:SELECT (SELECT m638_probe_temp()) FROM generate_series(1, 100000)\
         ?datasource=pg&outputType=StreamList",
    )
    .await;

    let mut out = producer
        .oneshot(exchange())
        .await
        .expect("the lazy StreamList call completes");

    take_first_chunk_and_drop(&mut out).await;

    // Captured before any borrow: the leak discriminator (0 after the fix,
    // 1 while the abandoned connection is re-pooled).
    let size_at_cancel = pool.size();

    // Observe first, assert after: the borrowed connection is the probe's
    // executor — a pool-level query would park on its own acquire.
    let mut conn = acquire_conn(&pool).await;
    let leak_count = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM m638_probe_table")
        .fetch_one(&mut *conn)
        .await;

    println!(
        "window-2 session-state evidence: size_at_cancel={size_at_cancel} \
         leak_count={leak_count:?}"
    );

    assert_eq!(
        size_at_cancel, 0,
        "an abandoned stream must not re-pool its connection: the pool held \
         {size_at_cancel} connection(s) right after the generator drop \
         (leak_count={leak_count:?})"
    );
    match leak_count {
        Ok(count) => panic!(
            "the borrowed connection still carries the abandoned stream's \
             temp table: count(*) returned {count}; the re-pooled session kept \
             its uncommitted transaction (size_at_cancel={size_at_cancel})"
        ),
        Err(sqlx::Error::Database(db)) => assert_eq!(
            db.code().as_deref(),
            Some("42P01"),
            "the temp-table probe must fail with the undefined-table 42P01, \
             got {} (size_at_cancel={size_at_cancel})",
            db.message()
        ),
        Err(other) => panic!(
            "the temp-table probe must fail with the undefined-table 42P01, \
             got {other} (size_at_cancel={size_at_cancel})"
        ),
    }
    drop(conn);
}

// ── Happy-path reuse pins (sql-cancel-repool task 1.3) ────────────────────

/// The completed-transaction path must keep reusing its connection: after an
/// acknowledged COMMIT the session hands the backend back to the pool, so the
/// next Auto producer call borrows it instead of discarding and replacing it.
///
/// `max_connections=1` makes a discarded backend fatal to the follow-up call
/// (the producer would park on the acquire), and the same backend PID pins
/// reuse over replacement. The committed row staying visible through the
/// reused pool connection is the third half of the proof.
#[tokio::test(flavor = "multi_thread")]
async fn committed_transaction_returns_a_reusable_connection() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS m638_hp_commit_rows CASCADE",
            "CREATE TABLE m638_hp_commit_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let session = SqlTxSession::open_on_pool(
        DS,
        &pool,
        tokio::time::Instant::now() + BLOCK_DEADLINE,
        ACQUIRE,
    )
    .await
    .expect("session opens on a healthy pool");
    session.begin().await.expect("lazy BEGIN");
    session
        .exec_statement_for_test("INSERT INTO m638_hp_commit_rows (note) VALUES ('committed')")
        .await
        .expect("the committed write is accepted inside the transaction");
    let outcome = session.commit().await.expect("COMMIT acknowledged");
    assert_eq!(outcome, TransactionOutcome::Committed);

    let pid_before = current_backend_pid(&pool).await;

    let producer = auto_producer(
        &h,
        "sql:insert into m638_hp_commit_rows (note) values ('via-sql')?datasource=pg",
    )
    .await;
    producer
        .oneshot(exchange())
        .await
        .expect("the Auto producer reuses the committed session's connection");

    let pid_after = current_backend_pid(&pool).await;
    assert_eq!(
        pid_before, pid_after,
        "a committed session must return its connection to the pool: on a \
         max_connections=1 pool the next borrower must be the same backend"
    );

    assert_eq!(
        scalar_i64(&pool, "SELECT count(*) FROM m638_hp_commit_rows").await,
        2,
        "both the committed row and the Auto producer's row persist"
    );
    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT count(*) FROM m638_hp_commit_rows WHERE note = 'committed'",
        )
        .await,
        1,
        "the committed row is visible through the reused pool connection"
    );
}

/// The rolled-back path must be just as reusable: `ROLLBACK` returns the
/// backend to the pool, so the next Auto producer call borrows the SAME
/// connection and the rolled-back row is absent while its own row persists.
#[tokio::test(flavor = "multi_thread")]
async fn rolled_back_transaction_returns_a_reusable_connection() {
    let (h, pool) = boot_transacted_harness_with(HarnessPool {
        max_connections: 1,
        ..HarnessPool::DEFAULT
    })
    .await;

    run_ddl(
        &pool,
        &[
            "DROP TABLE IF EXISTS m638_hp_rollback_rows CASCADE",
            "CREATE TABLE m638_hp_rollback_rows (id SERIAL PRIMARY KEY, note TEXT)",
        ],
    )
    .await;

    let session = SqlTxSession::open_on_pool(
        DS,
        &pool,
        tokio::time::Instant::now() + BLOCK_DEADLINE,
        ACQUIRE,
    )
    .await
    .expect("session opens on a healthy pool");
    session.begin().await.expect("lazy BEGIN");
    session
        .exec_statement_for_test("INSERT INTO m638_hp_rollback_rows (note) VALUES ('rolled')")
        .await
        .expect("the rolled-back write is accepted inside the transaction");
    let outcome = session.rollback().await.expect("bounded rollback");
    assert_eq!(outcome, TransactionOutcome::RolledBack);

    let pid_before = current_backend_pid(&pool).await;

    let producer = auto_producer(
        &h,
        "sql:insert into m638_hp_rollback_rows (note) values ('via-sql2')?datasource=pg",
    )
    .await;
    producer
        .oneshot(exchange())
        .await
        .expect("the Auto producer reuses the rolled-back session's connection");

    let pid_after = current_backend_pid(&pool).await;
    assert_eq!(
        pid_before, pid_after,
        "a rolled-back session must return its connection to the pool: on a \
         max_connections=1 pool the next borrower must be the same backend"
    );

    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT count(*) FROM m638_hp_rollback_rows WHERE note = 'rolled'",
        )
        .await,
        0,
        "the rolled-back row must be absent"
    );
    assert_eq!(
        scalar_i64(
            &pool,
            "SELECT count(*) FROM m638_hp_rollback_rows WHERE note = 'via-sql2'",
        )
        .await,
        1,
        "the Auto producer's row persists through the reused connection"
    );
}
