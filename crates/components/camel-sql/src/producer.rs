//! The sql producer: one statement (or batch) per exchange, on a pooled
//! connection — or on the block session's guarded connection when the step
//! joins a `transacted` block (sqltrans-exec 1.4).
//!
//! # Pool path (standalone steps)
//!
//! `Service::call` initializes the endpoint's pool lazily through the pool
//! cell, acquires one connection per statement run, and wraps it in a
//! [`DiscardOnDrop`] guard at the acquire site — before any user statement
//! runs. The guard is disarmed only on an explicit finish: a completed run
//! re-pools the connection as before, and a failed run hands it to
//! `release_after_error` (rollback + keep/discard per the classifier) to make
//! the cleanup decision itself. Because the guard is armed from acquire to
//! finish, a future cancelled between the acquire and the cleanup start
//! detaches and closes its connection instead of leaking it back into the
//! pool with unknown state. The same contract covers every single-mode pool
//! path: select, modify, batch, and StreamList — a StreamList consumer that
//! abandons the body mid-iteration drops the generator at an await point with
//! the guard armed, which detaches the connection synchronously. Batches keep
//! their own sqlx transaction (`BatchTxMode::Own`).
//!
//! # Join path (joined steps inside a transacted block)
//!
//! When the load-time compiler baked a [`JoinScope`] into the producer's
//! task (sqltrans-exec 1.3), the step is a joined step of that block: call
//! branches BEFORE any pool initialization, resolves the block session from
//! the task-local cell, verifies the datasource and the baked scope, and
//! lends the session's connection through [`SqlTxSession::lend`] for exactly
//! one statement run. A batch borrows the block's own transaction
//! (`BatchTxMode::Joined` — no begin/commit here: the block's transaction is
//! the unit of atomicity, so the batch never commits the whole block
//! mid-route). The join branch never initializes a pool: a missing block
//! session, a datasource mismatch, a scope mismatch, or a downcast failure
//! is a typed `TransactionError` propagated through
//! `CamelError::Transaction`, never a silent autocommit.
//!
//! # Intercept note (task 1.3 placement contract)
//!
//! Intercepted sends follow their FINAL URI: the load-time compiler wraps
//! `SkipTo` targets landing on joined sql URIs (the final URI decides), and
//! `DivertCopyTo` copy stages take the POOL path — only the real send of a
//! diversion is wrapped, so its copy stages execute outside the block
//! transaction exactly as a standalone step would.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use camel_api::datasource::DatasourceCatalog;
use camel_api::transaction::TransactionError;
use camel_api::transaction::join;
use camel_api::transaction::join::JoinScope;
use serde_json::json;
use sqlx::Acquire;
use sqlx::Any;
use sqlx::AnyConnection;
use sqlx::AnyPool;
use sqlx::any::AnyRow;
use sqlx::pool::PoolConnection;
use sqlx::pool::PoolOptions;
use tokio::sync::OnceCell;
use tower::Service;
use tracing::{debug, error, info, warn};

use crate::bind_kinds::{
    BatchPlan, BindMode, BindPlan, bind_batch_item, bind_single_item, plan_batch_binds, plan_binds,
};
use crate::config::{
    SqlEndpointConfig, SqlOutputType, TransactionMode, enrich_db_url_with_ssl, redact_db_url,
};
use crate::headers;
use crate::query::{PreparedQuery, is_select_query, parse_query_template, resolve_params};
use crate::session::SqlTxSession;
use crate::utils::{fetch_error, is_retryable_sqlx_error, row_to_json};
use camel_component_api::retry_async;
use camel_component_api::{
    Body, CamelError, Exchange, Message, RuntimeObservability, StreamBody, StreamMetadata,
};

#[derive(Clone)]
pub struct SqlProducer {
    pub(crate) config: SqlEndpointConfig,
    pub(crate) pool: Arc<OnceCell<Arc<AnyPool>>>,
    pub(crate) catalog: Option<Arc<dyn DatasourceCatalog>>,
    pub(crate) stopped: Arc<AtomicBool>,
    pub(crate) runtime: Arc<dyn RuntimeObservability>,
    /// Route identifier for ADR-0012 (g) health/observability calls.
    pub(crate) route_id: String,
    /// The endpoint's URI as written, for typed errors (`ManagedOutsideBlock`).
    /// Set by the endpoint constructors; programmatic `new` callers may leave
    /// it unset.
    endpoint_uri: Option<String>,
}

impl SqlProducer {
    pub fn new(
        config: SqlEndpointConfig,
        pool: Arc<OnceCell<Arc<AnyPool>>>,
        catalog: Option<Arc<dyn DatasourceCatalog>>,
        runtime: Arc<dyn RuntimeObservability>,
        route_id: impl Into<String>,
    ) -> Self {
        Self {
            config,
            pool,
            catalog,
            stopped: Arc::new(AtomicBool::new(false)),
            runtime,
            route_id: route_id.into(),
            endpoint_uri: None,
        }
    }

    /// Records the endpoint URI used in typed error messages.
    pub(crate) fn set_endpoint_uri(&mut self, uri: impl Into<String>) {
        self.endpoint_uri = Some(uri.into());
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        // Close the pool asynchronously in the background with a timeout
        if let Some(pool) = self.pool.get() {
            let pool = pool.clone();
            tokio::spawn(async move {
                if tokio::time::timeout(Duration::from_secs(5), pool.close())
                    .await
                    .is_err()
                {
                    tracing::warn!("SQL producer pool did not close within 5s");
                }
            });
        }
    }

    /// Resolves the query source based on priority:
    /// 1. Header `CamelSql.Query` (only if `allow_dynamic_query=true`)
    /// 2. Body (only if `allow_dynamic_query=true` AND `use_message_body_for_sql=true`)
    /// 3. Config query
    ///
    /// H7: header/body are untrusted exchange data (ADR-0032). Sourcing the
    /// query from them is full SQLi (incl. DDL). Both routes require the
    /// explicit `allow_dynamic_query=true` opt-in.
    pub(crate) fn resolve_query_source(exchange: &Exchange, config: &SqlEndpointConfig) -> String {
        if config.allow_dynamic_query {
            // Priority 1: Header
            if let Some(query_value) = exchange.input.header(headers::QUERY)
                && let Some(query_str) = query_value.as_str()
            {
                return query_str.to_string();
            }

            // Priority 2: Body (requires BOTH flags)
            if config.use_message_body_for_sql
                && let Some(body_text) = exchange.input.body.as_text()
            {
                return body_text.to_string();
            }
        }

        // Priority 3: Config query
        config.query.clone()
    }

    /// Health check: runs a simple `SELECT 1` query against the connection pool
    /// to verify database connectivity.
    ///
    /// Returns `Ok(())` if the database is reachable, or an error with details
    /// if the connection fails.
    pub async fn check_connection(&self) -> Result<(), CamelError> {
        let pool =
            if let (Some(catalog), Some(ds_name)) = (&self.catalog, &self.config.datasource_name) {
                let handle = catalog.get_pool(ds_name).await?;
                let arc_pool: Arc<AnyPool> = handle.downcast()?;
                // We don't cache this here — check_connection is a one-shot call
                arc_pool
            } else {
                self.pool
                    .get()
                    .ok_or_else(|| {
                        CamelError::ProcessorError("SQL connection pool not initialized".into())
                    })?
                    .clone()
            };

        debug!("Running health check: SELECT 1");
        sqlx::query("SELECT 1").execute(&*pool).await.map_err(|e| {
            warn!(error = %e, "SQL health check failed");
            CamelError::ProcessorError(format!("SQL health check failed: {}", e))
        })?;

        debug!("SQL health check passed");
        Ok(())
    }
}

impl Service<Exchange> for SqlProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        if self.stopped.load(Ordering::Relaxed) {
            return Poll::Ready(Err(CamelError::ProcessorError(
                "SQL producer stopped".into(),
            )));
        }
        if let Some(pool) = self.pool.get()
            && pool.is_closed()
        {
            return Poll::Ready(Err(CamelError::ProcessorError(
                "SQL connection pool is closed".into(),
            )));
        }
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let mut config = self.config.clone();
        let pool_cell = Arc::clone(&self.pool);
        let catalog = self.catalog.clone();
        let runtime = Arc::clone(&self.runtime);
        let route_id = self.route_id.clone();
        let endpoint_uri = self.endpoint_uri.clone();

        Box::pin(async move {
            // SQL-014: resolve file-based query before pool init, regardless of pool source
            config.resolve_defaults();
            config.resolve_file_query().await?;

            // The mode gates the join. `Managed` joins only through a block's
            // baked scope: with one it is a joined step (below), without one it
            // fails typed instead of silently auto-committing. `Auto` is
            // autonomous everywhere — it always takes the pool path, even
            // inside a block, and never joins.
            match (config.transaction_mode.clone(), JoinScope::current()) {
                (TransactionMode::Managed, Some(baked_scope)) => {
                    // A baked scope makes this a joined step of a transacted
                    // block — join through the block session instead of
                    // initializing a pool. The branch returns BEFORE pool init,
                    // so a joined step can never allocate or touch the endpoint
                    // pool (a missing/mismatched join is a typed
                    // TransactionError, never a silent autocommit).
                    return run_joined_statement(config, exchange, baked_scope).await;
                }
                (TransactionMode::Managed, None) => {
                    return Err(CamelError::Transaction(
                        TransactionError::ManagedOutsideBlock {
                            uri: camel_api::redact::redact_url(
                                endpoint_uri.as_deref().unwrap_or_default(),
                            ),
                        },
                    ));
                }
                (TransactionMode::Auto, _) => {}
            }

            // Get or initialize the connection pool
            let pool: &Arc<AnyPool> = pool_cell
                .get_or_try_init(|| async {
                    // Catalog path: resolve shared pool from the datasource catalog
                    let ds_name = config.datasource_name.clone();
                    if let (Some(ref cat), Some(ref name)) = (catalog, ds_name) {
                        let handle = cat.get_pool(name).await?;
                        return handle.downcast::<AnyPool>();
                    }

                    let db_url = enrich_db_url_with_ssl(&config.db_url, &config)?;

                    // Install all compiled-in sqlx drivers so AnyPool can resolve them.
                    // This is idempotent; safe to call multiple times.
                    sqlx::any::install_default_drivers();

                    let max_conn = config.max_connections.ok_or_else(|| {
                        CamelError::Config("max_connections not resolved for SQL pool".into())
                    })?;
                    let min_conn = config.min_connections.ok_or_else(|| {
                        CamelError::Config("min_connections not resolved for SQL pool".into())
                    })?;
                    let idle_timeout = config.idle_timeout_secs.ok_or_else(|| {
                        CamelError::Config("idle_timeout_secs not resolved for SQL pool".into())
                    })?;
                    let max_lifetime = config.max_lifetime_secs.ok_or_else(|| {
                        CamelError::Config("max_lifetime_secs not resolved for SQL pool".into())
                    })?;

                    info!(
                        db_url = %redact_db_url(&config.db_url),
                        "SQL producer pool initializing"
                    );
                    let retry_policy = &config.retry;
                    let pool = retry_async::<_, _, _, _, sqlx::Error>(
                        retry_policy,
                        "sql",
                        "producer-pool-init",
                        || {
                            async {
                                PoolOptions::new()
                                    .max_connections(max_conn)
                                    .min_connections(min_conn)
                                    .idle_timeout(Duration::from_secs(idle_timeout))
                                    .max_lifetime(Duration::from_secs(max_lifetime))
                                    .connect(&db_url)
                                    .await
                            }
                        },
                        is_retryable_sqlx_error,
                        Some(runtime.metrics().as_ref()),
                    )
                    .await
                    .map_err(|e| {
                        runtime.health().force_unhealthy_for_route(
                            &route_id,
                            "g:sql:producer-pool-init",
                            &e.to_string(),
                        );
                        // log-policy: outside-contract
                        error!(error = %e, db_url = %redact_db_url(&config.db_url), "Failed to connect to database");
                        CamelError::EndpointCreationFailed(format!(
                            "Failed to connect to database: {}",
                            e
                        ))
                    })?;
                    Ok(Arc::new(pool))
                })
                .await
                .map_err(|e: CamelError| e.clone())?;

            // Resolve query string
            let query_str = Self::resolve_query_source(&exchange, &config);

            debug!(
                query = %query_str,
                "executing SQL query"
            );

            // Execute based on mode
            if config.batch {
                // Batch mode: execute_batch handles its own template parsing per item
                run_batch(pool.as_ref(), &config, &mut exchange).await?;
            } else if config.use_placeholder {
                // Placeholder processing enabled (default): parse template, resolve params, apply header override
                let prepared = resolve_single_prepared(&exchange, query_str, &config)?;

                debug!(
                    "Executing prepared SQL ({} bindings)",
                    prepared.bindings.len()
                );

                if is_select_query(&prepared.sql) {
                    run_select(pool.as_ref(), &prepared, &config, &mut exchange).await?;
                } else {
                    run_modify(pool.as_ref(), &prepared, &config, &mut exchange).await?;
                }
            } else {
                // use_placeholder=false: execute query as-is without template parsing
                debug!("Executing raw SQL (placeholder processing disabled)");
                let prepared = resolve_single_prepared(&exchange, query_str, &config)?;

                if is_select_query(&prepared.sql) {
                    run_select(pool.as_ref(), &prepared, &config, &mut exchange).await?;
                } else {
                    run_modify(pool.as_ref(), &prepared, &config, &mut exchange).await?;
                }
            }

            Ok(exchange)
        })
    }
}

/// What to do with a pooled connection after a failed statement.
enum RollbackDisposition {
    /// Roll back and return the connection to the pool.
    Keep,
    /// Roll back, detach, and close the connection; never re-pool it.
    Discard,
}

/// SQLite's message when `ROLLBACK` runs with no transaction open: the
/// connection is known-clean, so it is safe to re-pool.
const SQLITE_NO_ACTIVE_TRANSACTION: &str = "cannot rollback - no transaction is active";

/// Classifies a driver error message into a rollback disposition.
///
/// Fail-closed: only the exact SQLite "no open transaction" message keeps
/// the connection. Anything else — including the same text wrapped in
/// driver context — discards it, because the connection state is unknown.
fn classify_db_message(msg: &str) -> RollbackDisposition {
    if msg == SQLITE_NO_ACTIVE_TRANSACTION {
        RollbackDisposition::Keep
    } else {
        RollbackDisposition::Discard
    }
}

/// Classifies a `ROLLBACK` failure into a rollback disposition.
fn classify_rollback_error(err: &sqlx::Error) -> RollbackDisposition {
    match err {
        sqlx::Error::Database(db) => classify_db_message(db.message()),
        sqlx::Error::AnyDriverError(inner) => match inner.downcast_ref::<sqlx::Error>() {
            Some(inner) => classify_rollback_error(inner),
            None => RollbackDisposition::Discard,
        },
        _ => RollbackDisposition::Discard,
    }
}

/// Owns a pooled connection whose state is unknown until the run explicitly
/// finishes.
///
/// Armed at the acquire site on every single-mode pool path (select, modify,
/// batch, StreamList) and disarmed only on an explicit finish: a completed run
/// or a failure handed to `release_after_error` for its keep/discard decision.
/// Dropping it while still armed — a cancelled call between acquire and
/// cleanup, or an abandoned stream generator — detaches the connection and
/// closes it instead of returning it to the pool. `disarm` gives the
/// connection back so the caller can re-pool it.
struct DiscardOnDrop(Option<PoolConnection<Any>>);

impl DiscardOnDrop {
    /// Releases the connection to the caller, which drops it back into the
    /// pool.
    fn disarm(mut self) -> PoolConnection<Any> {
        self.0.take().expect("guard disarmed twice") // allow-unwrap
    }

    /// Mutable access to the guarded connection.
    fn conn_mut(&mut self) -> &mut PoolConnection<Any> {
        self.0.as_mut().expect("guard used after disarm") // allow-unwrap
    }
}

impl Drop for DiscardOnDrop {
    fn drop(&mut self) {
        if let Some(conn) = self.0.take() {
            // Detach first so the pool never sees this connection again;
            // dropping the detached handle closes it.
            drop(conn.detach());
        }
    }
}

/// Rolls back a failed statement on `conn`, then either returns the
/// connection to the pool (benign rollback: nothing was open) or closes it
/// (unknown state). Always returns `original` unchanged.
pub(crate) async fn release_after_error(
    conn: PoolConnection<Any>,
    original: CamelError,
) -> CamelError {
    let mut guard = DiscardOnDrop(Some(conn));
    let rollback = sqlx::query(sqlx::AssertSqlSafe("ROLLBACK"))
        .execute(&mut **guard.conn_mut())
        .await;

    match rollback {
        Ok(_) => drop(guard.disarm()),
        Err(e) if matches!(classify_rollback_error(&e), RollbackDisposition::Keep) => {
            // log-policy: handler-owned
            // (category a: single-mode rollback failure inside producer pipeline)
            debug!(error = %e, "Rollback found no active transaction; keeping connection");
            drop(guard.disarm());
        }
        Err(e) => {
            // log-policy: handler-owned
            // (category a: single-mode rollback failure inside producer pipeline)
            warn!(error = %e, "Rollback failed; discarding connection with unknown state");
        }
    }

    original
}

/// Borrowed connection surface for one statement run.
///
/// The producer acquires a pooled connection for the statement and lends it
/// through this handle; a joined step lends its session's guarded connection
/// the same way. The execute fns never acquire or release: the caller owns
/// the connection and keeps `release_after_error` on its error path, so a
/// failed statement still rolls back before the connection is re-pooled or
/// discarded.
pub(crate) struct DbHandle<'a> {
    conn: &'a mut AnyConnection,
}

impl<'a> DbHandle<'a> {
    /// Wraps a borrowed connection for one statement run.
    pub(crate) fn new(conn: &'a mut AnyConnection) -> Self {
        Self { conn }
    }

    /// Borrows the connection for one planner or execute call.
    ///
    /// Each lend is a reborrow of `&mut self`, so two sequential lends are
    /// fine and two concurrent ones are a compile error: one statement holds
    /// the connection at a time.
    pub(crate) fn lend(&mut self) -> &mut AnyConnection {
        self.conn
    }
}

/// Acquires one pooled connection for a statement run.
async fn acquire_connection(pool: &AnyPool) -> Result<PoolConnection<Any>, CamelError> {
    pool.acquire()
        .await
        .map_err(|e| fetch_error("Failed to acquire database connection", e))
}

/// Executes one single-mode SELECT on the borrowed connection, planning the
/// binds first (bd rc-mn139). Statements without bindings plan to the
/// default persistent path with no probe and no binds.
async fn fetch_single_rows(
    db: &mut DbHandle<'_>,
    prepared: &PreparedQuery,
) -> Result<Vec<AnyRow>, CamelError> {
    let plan = plan_binds(
        db.lend(),
        &prepared.sql,
        &[prepared.bindings.as_slice()],
        BindMode::Single,
    )
    .await?;
    let query = sqlx::query(sqlx::AssertSqlSafe(plan.sql.as_str())).persistent(plan.persistent);
    let query = bind_single_item(query, &prepared.bindings, &plan.targets)?;
    query
        .fetch_all(db.lend())
        .await
        .map_err(|e| fetch_error("SQL query failed", e))
}

/// Executes a SELECT query on the borrowed connection and populates the
/// exchange body with results (SelectOne / SelectList).
///
/// StreamList never runs on a borrowed connection: it keeps deferred pooled
/// acquisition (`execute_stream_list`), and StreamList production inside a
/// block is rejected at load.
async fn execute_select_borrowed(
    db: &mut DbHandle<'_>,
    prepared: &PreparedQuery,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    match config.output_type {
        SqlOutputType::SelectOne => {
            // fetch_all and take first row
            let rows = fetch_single_rows(db, prepared).await?;

            let count = rows.len();
            debug!(rows = count, "SQL query completed");
            let json_rows: Vec<serde_json::Value> = rows
                .iter()
                .map(row_to_json)
                .collect::<Result<Vec<_>, _>>()?;

            if let Some(first_row) = json_rows.into_iter().next() {
                exchange.input.body = Body::Json(first_row);
            } else {
                exchange.input.body = Body::Empty;
            }
            debug!("SelectOne returned {} row", if count > 0 { 1 } else { 0 });
            exchange
                .input
                .set_header(headers::ROW_COUNT, serde_json::json!(count));
        }
        SqlOutputType::SelectList => {
            // fetch_all for list output
            let rows = fetch_single_rows(db, prepared).await?;

            let count = rows.len();
            debug!(rows = count, "SQL query completed");
            let json_rows: Vec<serde_json::Value> = rows
                .iter()
                .map(row_to_json)
                .collect::<Result<Vec<_>, _>>()?;

            exchange.input.body = Body::Json(serde_json::Value::Array(json_rows));
            debug!("SelectList returned {} rows", count);
            exchange
                .input
                .set_header(headers::ROW_COUNT, serde_json::json!(count));
        }
        SqlOutputType::StreamList => {
            return Err(CamelError::ProcessorError(
                "internal: StreamList keeps deferred pooled acquisition and never runs on a borrowed connection"
                    .to_string(),
            ));
        }
    }

    Ok(())
}

/// Executes a StreamList SELECT: the stream acquires its pooled connection
/// lazily when the exchange body is drained, so no connection is borrowed for
/// the duration of the route step.
async fn execute_stream_list(
    pool: &AnyPool,
    prepared: &PreparedQuery,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    use futures::TryStreamExt;

    let pool_clone = pool.clone();
    let sql_str = prepared.sql.clone();
    let bindings = prepared.bindings.clone();

    // Build the stream that reads rows on demand and serializes to NDJSON bytes
    let byte_stream = async_stream::try_stream! {
        // Armed from the lazy acquire: if the consumer abandons the stream
        // mid-iteration, dropping the generator here detaches the connection
        // instead of re-pooling it with an open transaction and session state.
        let mut guard = DiscardOnDrop(Some(
            pool_clone
                .acquire()
                .await
                .map_err(|e| fetch_error("Failed to acquire database connection", e))?,
        ));

        // Plan and execute against the SAME pooled connection so
        // normalization targets the OIDs of the statement that
        // actually runs (bd rc-mn139).
        let plan = match plan_binds(
            guard.conn_mut(),
            &sql_str,
            &[bindings.as_slice()],
            BindMode::Single,
        )
        .await
        {
            Ok(plan) => plan,
            Err(original) => {
                // `try_stream!` turns `?` into "yield the error and
                // return", but the compiler still sees the `Ok` arm
                // as reachable; that arm must diverge for the
                // connection move to be accepted.
                Err::<BindPlan, CamelError>(release_after_error(guard.disarm(), original).await)?;
                unreachable!("`release_after_error` always propagates the error")
            }
        };
        let q = sqlx::query(sqlx::AssertSqlSafe(plan.sql.as_str()))
            .persistent(plan.persistent);
        let q = match bind_single_item(q, &bindings, &plan.targets) {
            Ok(q) => q,
            Err(original) => {
                Err::<_, CamelError>(release_after_error(guard.disarm(), original).await)?;
                unreachable!("`release_after_error` always propagates the error")
            }
        };
        let mut rows = q.fetch(&mut **guard.conn_mut());
        let mut failure: Option<CamelError> = None;
        loop {
            let row = match rows.try_next().await {
                Ok(Some(row)) => row,
                Ok(None) => break,
                Err(e) => {
                    failure = Some(fetch_error("Query execution failed", e));
                    break;
                }
            };
            let json_val = match row_to_json(&row) {
                Ok(json_val) => json_val,
                Err(original) => {
                    failure = Some(original);
                    break;
                }
            };
            let mut bytes = match serde_json::to_vec(&json_val) {
                Ok(bytes) => bytes,
                Err(e) => {
                    failure = Some(CamelError::ProcessorError(format!(
                        "JSON serialization failed: {}",
                        e
                    )));
                    break;
                }
            };
            bytes.push(b'\n');
            yield Bytes::from(bytes);
        }
        // `rows` borrows the connection: end the borrow before
        // handing the connection to the rollback.
        drop(rows);
        match failure {
            Some(original) => {
                Err::<(), CamelError>(release_after_error(guard.disarm(), original).await)?;
                unreachable!("`release_after_error` always propagates the error")
            }
            // Exhausted with no failure: healthy re-pool, exactly as before.
            None => drop(guard.disarm()),
        }
    };

    exchange.input.body = Body::Stream(StreamBody {
        stream: Arc::new(tokio::sync::Mutex::new(Some(Box::pin(byte_stream)))),
        metadata: StreamMetadata {
            content_type: Some("application/x-ndjson".to_string()),
            size_hint: None,
            origin: None,
        },
    });
    debug!("StreamList: created lazy stream (rows fetched on demand)");
    // Note: ROW_COUNT not set for StreamList since row count is unknown until exhausted

    Ok(())
}

/// Executes a modification query (INSERT/UPDATE/DELETE) on the borrowed
/// connection. The caller releases the connection (and rolls back) on every
/// error returned here.
async fn execute_modify_borrowed(
    db: &mut DbHandle<'_>,
    prepared: &PreparedQuery,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let plan = plan_binds(
        db.lend(),
        &prepared.sql,
        &[prepared.bindings.as_slice()],
        BindMode::Single,
    )
    .await?;
    let query = sqlx::query(sqlx::AssertSqlSafe(plan.sql.as_str())).persistent(plan.persistent);
    let query = bind_single_item(query, &prepared.bindings, &plan.targets)?;
    let result = query.execute(db.lend()).await.map_err(|e| {
        warn!(error = %e, "SQL query failed");
        CamelError::ProcessorError(format!("Query execution failed: {}", e))
    })?;

    let rows_affected = result.rows_affected();

    // Fix 4: Implement expected_update_count validation
    if let Some(expected) = config.expected_update_count
        && rows_affected as i64 != expected
    {
        warn!(expected, actual = rows_affected, "Row count mismatch");
        return Err(CamelError::ProcessorError(format!(
            "Expected {} rows affected, got {}",
            expected, rows_affected
        )));
    }

    exchange
        .input
        .set_header(headers::UPDATE_COUNT, serde_json::json!(rows_affected));

    if config.noop {
        // Preserve original body
    } else {
        exchange.input.body = Body::Json(json!({ "rowsAffected": rows_affected }));
    }

    debug!(rows = rows_affected, "SQL modify query completed");

    Ok(())
}

/// Transaction ownership for one batch run (sqltrans-exec 1.4).
///
/// `Own`: the batch begins and commits its own sqlx transaction on the
/// borrowed connection (the pool path, as today). `Joined`: planning and
/// item execution run straight on the LENT `&mut AnyConnection` with NO
/// begin/commit — the block's own transaction is the unit of atomicity, so
/// the batch must not commit the whole block mid-route (its own COMMIT would
/// leave later joined steps in autocommit, silently breaking the canonical
/// joined-batch-rollback scenario).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchTxMode {
    /// The batch owns its transaction: begin/commit around the items.
    Own,
    /// The block session owns the transaction: run straight on the lent
    /// connection, no begin/commit.
    Joined,
}

/// Executes a batch of queries from a JSON array body on the borrowed
/// connection. `BatchTxMode::Own` wraps the items in the batch's own
/// sqlx transaction; `BatchTxMode::Joined` runs the items straight on the
/// block session's lent connection inside the block's open transaction.
///
/// Bind-kind safety (bd rc-fef4z, rc-7e681, rc-0eiqm): sqlx keys its
/// statement cache by SQL text alone and fixes parameter OIDs at the first
/// `Parse`, so a position that carries different Rust bind kinds across
/// items silently reinterprets bits. Every item is resolved up front, all
/// planning and the whole-batch/read-back decision go through the shared
/// `plan_batch_binds` entry point on the in-flight transaction, and
/// execution follows the returned `BatchPlan`.
async fn execute_batch_borrowed(
    db: &mut DbHandle<'_>,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
    tx_mode: BatchTxMode,
) -> Result<(), CamelError> {
    // Body must be JSON array of arrays
    let body_json = match &exchange.input.body {
        Body::Json(val) => val,
        _ => {
            return Err(CamelError::ProcessorError(
                "Batch mode requires body to be a JSON array of arrays".to_string(),
            ));
        }
    };

    let batch_data = body_json
        .as_array()
        .ok_or_else(|| {
            CamelError::ProcessorError("Batch mode requires body to be a JSON array".to_string())
        })?
        .clone();

    // Parse template from config query
    let template = parse_query_template(&config.query, config.placeholder)?;

    // Resolve every item up front: IN-clause expansion rewrites
    // `in (:list)` into one placeholder per element, so items of one batch
    // can resolve to different texts and the bind-kind scan must see the
    // whole batch.
    let mut prepared_items = Vec::with_capacity(batch_data.len());
    for (batch_idx, params_array) in batch_data.iter().enumerate() {
        // Each item must be an array of parameters
        params_array.as_array().ok_or_else(|| {
            CamelError::ProcessorError(format!(
                "Batch item at index {} must be a JSON array of parameters",
                batch_idx
            ))
        })?;

        // Create a temporary exchange with the params as body for resolution
        let temp_msg = Message::new(Body::Json(params_array.clone()));
        let temp_exchange = Exchange::new(temp_msg);

        prepared_items.push(resolve_params(
            &template,
            &temp_exchange,
            &config.in_separator,
        )?);
    }

    let items: Vec<(String, Vec<serde_json::Value>)> = prepared_items
        .iter()
        .map(|prepared| (prepared.sql.clone(), prepared.bindings.clone()))
        .collect();

    let total_rows_affected = match tx_mode {
        BatchTxMode::Own => {
            // Fix 2: Batch operations must be wrapped in a transaction. The
            // transaction lives on the borrowed connection: standalone
            // execution keeps its own batch transaction.
            let mut tx = db.lend().begin().await.map_err(|e| {
                // log-policy: handler-owned
                // (category a: tx begin failure inside producer pipeline)
                warn!(error = %e, "Failed to begin transaction");
                CamelError::ProcessorError(format!("Failed to begin transaction: {}", e))
            })?;

            // Every plan, including the named read-backs, is decided BEFORE
            // item 0 executes: a mismatch discovered on a later shape still
            // sends the whole batch to the aliases.
            let plan = plan_batch_binds(&mut tx, &items).await?;

            let total_rows_affected =
                run_batch_items(&mut tx, &plan, &prepared_items, config).await?;

            // Commit the transaction
            tx.commit().await.map_err(|e| {
                // log-policy: handler-owned
                // (category a: tx commit failure inside producer pipeline)
                warn!(error = %e, "Failed to commit transaction");
                CamelError::ProcessorError(format!("Failed to commit transaction: {}", e))
            })?;

            Ok(total_rows_affected)
        }
        BatchTxMode::Joined => {
            // Joined step (sqltrans-exec 1.4): the block's own transaction is
            // the unit of atomicity — planning and item execution run
            // straight on the lent connection with NO begin/commit (the
            // batch's own COMMIT would commit the whole block mid-route and
            // leave later joined steps in autocommit).
            let plan = plan_batch_binds(db.lend(), &items).await?;
            run_batch_items(db.lend(), &plan, &prepared_items, config).await
        }
    }?;

    exchange.input.set_header(
        headers::UPDATE_COUNT,
        serde_json::json!(total_rows_affected),
    );

    debug!(
        "Batch execution completed, total rows affected: {}",
        total_rows_affected
    );

    Ok(())
}

/// Runs the planned batch items on one connection (the `Own` arm's
/// in-flight transaction or the `Joined` arm's lent session connection) and
/// returns the total rows affected.
async fn run_batch_items(
    exec: &mut AnyConnection,
    plan: &BatchPlan,
    prepared_items: &[PreparedQuery],
    config: &SqlEndpointConfig,
) -> Result<u64, CamelError> {
    let mut total_rows_affected: u64 = 0;

    for (batch_idx, prepared) in prepared_items.iter().enumerate() {
        let (query, targets) = match plan {
            // Uncached fallback: execute a semantically identical alias text
            // in its own cache namespace with persistent(false), so every
            // item prepares an unnamed statement whose parameter types
            // derive from the precomputed alias binds. Nothing is cached and
            // nothing else uses this namespace, so no incompatible cached
            // entry can be reused. Every item uses its precomputed targets:
            // the whole-batch rule already decided them.
            BatchPlan::Aliased { targets } => {
                let fallback_sql = format!("{} /* batch-bind-kinds-fallback */", prepared.sql);
                let query = sqlx::query(sqlx::AssertSqlSafe(fallback_sql)).persistent(false);
                (query, targets[batch_idx].clone())
            }
            // Named: the read-back agreed with the shape's probe kinds, so
            // the item binds against the statement that actually executes.
            BatchPlan::Named { per_item_targets } => {
                let query = sqlx::query(sqlx::AssertSqlSafe(prepared.sql.clone()));
                (query, per_item_targets[batch_idx].clone())
            }
        };

        let query = bind_batch_item(query, &prepared.bindings, &targets, batch_idx)?;

        let result = query.execute(&mut *exec).await.map_err(|e| {
            // log-policy: handler-owned
            // (category a: batch query execution failure inside producer pipeline)
            warn!("Batch query execution failed at index {}: {}", batch_idx, e);
            CamelError::ProcessorError(format!("Batch query execution failed: {}", e))
        })?;

        // Validate expected_update_count per batch item
        if let Some(expected) = config.expected_update_count
            && result.rows_affected() as i64 != expected
        {
            // log-policy: handler-owned
            // (category a: expected_update_count mismatch inside producer pipeline)
            warn!(
                "Batch item {}: expected {} rows affected, got {}",
                batch_idx,
                expected,
                result.rows_affected()
            );
            return Err(CamelError::ProcessorError(format!(
                "Batch item {}: expected {} rows affected, got {}",
                batch_idx,
                expected,
                result.rows_affected()
            )));
        }

        total_rows_affected += result.rows_affected();
    }

    Ok(total_rows_affected)
}

/// Resolves the single-statement [`PreparedQuery`] for one exchange: the
/// template parse, parameter resolution, and the `CamelSql.Parameters`
/// header override — shared verbatim by the pool path and the joined path
/// (sqltrans-exec 1.4: "single statements share the pool path's helpers; no
/// bind-path change").
fn resolve_single_prepared(
    exchange: &Exchange,
    query_str: String,
    config: &SqlEndpointConfig,
) -> Result<PreparedQuery, CamelError> {
    if !config.use_placeholder {
        // use_placeholder=false: execute the query as-is without template
        // parsing.
        return Ok(PreparedQuery {
            sql: query_str,
            bindings: vec![],
        });
    }
    let template = parse_query_template(&query_str, config.placeholder)?;
    let mut prepared = resolve_params(&template, exchange, &config.in_separator)?;

    // CamelSql.Parameters header override
    if let Some(params_value) = exchange.input.header(headers::PARAMETERS) {
        if let Some(arr) = params_value.as_array() {
            if arr.len() != prepared.bindings.len() {
                warn!(
                    expected = prepared.bindings.len(),
                    got = arr.len(),
                    header = headers::PARAMETERS,
                    "Parameter count mismatch — SQL has {} placeholders but header provides {} values",
                    prepared.bindings.len(),
                    arr.len()
                );
            }
            debug!(
                "Overriding bindings from {} header with {} parameters",
                headers::PARAMETERS,
                arr.len()
            );
            prepared.bindings = arr.clone();
        } else {
            warn!(
                header = headers::PARAMETERS,
                "Header is present but not a JSON array — ignoring parameter override"
            );
        }
    }

    Ok(prepared)
}

/// Runs one single-mode SELECT from the pool: StreamList keeps deferred
/// pooled acquisition, every other output type runs on a connection borrowed
/// for the statement run. The connection is released through
/// `release_after_error` on failure.
async fn run_select(
    pool: &AnyPool,
    prepared: &PreparedQuery,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    if config.output_type == SqlOutputType::StreamList {
        return execute_stream_list(pool, prepared, exchange).await;
    }

    let mut guard = DiscardOnDrop(Some(acquire_connection(pool).await?));
    let executed = {
        let mut db = DbHandle::new(guard.conn_mut());
        execute_select_borrowed(&mut db, prepared, config, exchange).await
    };
    match executed {
        Ok(()) => {
            drop(guard.disarm());
            Ok(())
        }
        Err(original) => Err(release_after_error(guard.disarm(), original).await),
    }
}

/// Runs one single-mode modification from the pool, lending the acquired
/// connection for the statement run.
async fn run_modify(
    pool: &AnyPool,
    prepared: &PreparedQuery,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let mut guard = DiscardOnDrop(Some(acquire_connection(pool).await?));
    let executed = {
        let mut db = DbHandle::new(guard.conn_mut());
        execute_modify_borrowed(&mut db, prepared, config, exchange).await
    };
    match executed {
        Ok(()) => {
            drop(guard.disarm());
            Ok(())
        }
        Err(original) => Err(release_after_error(guard.disarm(), original).await),
    }
}

/// Runs a batch from the pool, lending the acquired connection for the batch
/// and its own transaction.
async fn run_batch(
    pool: &AnyPool,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    let mut guard = DiscardOnDrop(Some(acquire_connection(pool).await?));
    let executed = {
        let mut db = DbHandle::new(guard.conn_mut());
        execute_batch_borrowed(&mut db, config, exchange, BatchTxMode::Own).await
    };
    match executed {
        Ok(()) => {
            drop(guard.disarm());
            Ok(())
        }
        Err(original) => Err(release_after_error(guard.disarm(), original).await),
    }
}

/// Runs one joined statement on the block session's connection
/// (sqltrans-exec 1.4).
///
/// Admission order, all typed and fail-closed: absent `BLOCK_SESSION` or a
/// datasource mismatch → `JoinSessionMissing`; baked-scope mismatch →
/// `JoinScopeMismatch` naming expected and found scope ids; a downcast
/// failure → `JoinSessionMissing` (a miscompiled-session case). The
/// statement run then goes through the session's `lend` + the existing
/// `DbHandle` helpers — one statement per lend, and the joined branch never
/// initializes a pool.
async fn run_joined_statement(
    config: SqlEndpointConfig,
    mut exchange: Exchange,
    baked_scope: JoinScope,
) -> Result<Exchange, CamelError> {
    let datasource = config.datasource_name.clone().unwrap_or_default();
    // The block session is task-local and is installed by whichever task polls
    // the step. A tower::buffer::Buffer layer is safe: its worker only runs the
    // synchronous call and returns the response future to the caller, so a
    // buffered joined step is still polled inside the block's session scope.
    // A genuinely task-spawning layer (none in-tree) would lose the session;
    // fail typed below instead of auto-committing.
    let Some(block) = join::current_block_session() else {
        return Err(CamelError::Transaction(
            TransactionError::JoinSessionMissing { datasource },
        ));
    };
    if block.datasource() != datasource {
        return Err(CamelError::Transaction(
            TransactionError::JoinSessionMissing { datasource },
        ));
    }
    let found_scope = block.scope();
    if found_scope != baked_scope {
        return Err(CamelError::Transaction(
            TransactionError::JoinScopeMismatch {
                datasource,
                expected_scope: baked_scope.get(),
                found_scope: found_scope.get(),
            },
        ));
    }
    // The session Arc is the port object; recover the concrete session by
    // trait-object upcast (the `Any` supertrait).
    let any: Arc<dyn std::any::Any + Send + Sync> = block.session();
    let Ok(session) = any.downcast::<SqlTxSession>() else {
        return Err(CamelError::Transaction(
            TransactionError::JoinSessionMissing { datasource },
        ));
    };

    if config.batch {
        // Joined batch: the block's own transaction is the unit of
        // atomicity — the batch runs straight on the lent connection with
        // no begin/commit of its own (BatchTxMode::Joined).
        // Lend-before-validate asymmetry (rc-ncnix, accepted at the mission-626 review): a caught malformed joined-batch body marks the session rollback-only and dooms the block, while the single path validates before its lend and leaves the block free to commit — do not reorder without a behaviour-changing spec delta.
        let mut guard = session.lend().await.map_err(CamelError::Transaction)?;
        let executed = {
            let mut db = DbHandle::new(guard.conn());
            execute_batch_borrowed(&mut db, &config, &mut exchange, BatchTxMode::Joined).await
        };
        guard.acknowledge(executed.is_ok());
        executed?;
        return Ok(exchange);
    }

    // Single statement: identical query resolution to the pool path.
    let query_str = SqlProducer::resolve_query_source(&exchange, &config);
    let prepared = resolve_single_prepared(&exchange, query_str, &config)?;

    let mut guard = session.lend().await.map_err(CamelError::Transaction)?;
    let executed = {
        let mut db = DbHandle::new(guard.conn());
        if is_select_query(&prepared.sql) {
            execute_select_borrowed(&mut db, &prepared, &config, &mut exchange).await
        } else {
            execute_modify_borrowed(&mut db, &prepared, &config, &mut exchange).await
        }
    };
    guard.acknowledge(executed.is_ok());
    executed?;
    Ok(exchange)
}

// Pool-facing adapters for the existing producer suite: the tests drive the
// executor by pool, so each adapter acquires one connection exactly like
// `Service::call` does and hands it to the borrowed path. Production routes
// through `run_select`/`run_modify`/`run_batch` directly.
#[cfg(test)]
async fn execute_select(
    pool: &AnyPool,
    prepared: &PreparedQuery,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    run_select(pool, prepared, config, exchange).await
}

#[cfg(test)]
async fn execute_modify(
    pool: &AnyPool,
    prepared: &PreparedQuery,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    run_modify(pool, prepared, config, exchange).await
}

#[cfg(test)]
async fn execute_batch(
    pool: &AnyPool,
    config: &SqlEndpointConfig,
    exchange: &mut Exchange,
) -> Result<(), CamelError> {
    run_batch(pool, config, exchange).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bind_kinds::BindTarget;
    use crate::bind_kinds::bind_json_values;
    use camel_api::MetricsCollector;
    use camel_component_api::HealthCheckRegistry;
    use camel_component_api::test_support::PanicRuntimeObservability;
    fn test_rt() -> std::sync::Arc<dyn camel_component_api::RuntimeObservability> {
        std::sync::Arc::new(PanicRuntimeObservability)
    }
    use camel_component_api::Message;
    use camel_component_api::UriConfig;
    use sqlx::any::AnyPoolOptions;
    use std::sync::Arc;
    use std::sync::Mutex;
    use tokio::sync::OnceCell;

    // ── Recording health fixture for ADR-0012 (g) tests ───────────────────

    #[derive(Debug, Default)]
    struct RecordingHealth {
        forced: Mutex<Vec<(String, String, String)>>,
    }

    impl HealthCheckRegistry for RecordingHealth {
        fn force_unhealthy_for_route(&self, route_id: &str, name: &str, reason: &str) {
            self.forced.lock().unwrap().push((
                route_id.to_string(),
                name.to_string(),
                reason.to_string(),
            ));
        }
    }

    struct NoopMetrics;

    impl MetricsCollector for NoopMetrics {
        fn record_exchange_duration(&self, _: &str, _: Duration) {}
        fn increment_errors(&self, _: &str, _: &str) {}
        fn increment_exchanges(&self, _: &str) {}
        fn set_queue_depth(&self, _: &str, _: usize) {}
        fn record_circuit_breaker_change(&self, _: &str, _: &str, _: &str) {}
    }

    struct RecordingRuntime {
        health: Arc<RecordingHealth>,
    }

    impl RuntimeObservability for RecordingRuntime {
        fn metrics(&self) -> Arc<dyn MetricsCollector> {
            Arc::new(NoopMetrics)
        }
        fn health(&self) -> Arc<dyn HealthCheckRegistry> {
            self.health.clone()
        }
    }

    async fn sqlite_pool() -> AnyPool {
        sqlx::any::install_default_drivers();
        // Per-attempt deadline (lintwiden D4.3): a wedged pool connect
        // must fail the helper instead of parking it.
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            AnyPoolOptions::new()
                .max_connections(1)
                .connect("sqlite::memory:"),
        )
        .await
        .expect("sqlite pool connect timed out after 10s")
        .expect("sqlite pool")
    }

    async fn seed_items_table(pool: &AnyPool) {
        sqlx::query(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, done INTEGER DEFAULT 0)",
        )
        .execute(pool)
        .await
        .expect("create table");
        sqlx::query("INSERT INTO items (id, name, done) VALUES (1, 'a', 0), (2, 'b', 0)")
            .execute(pool)
            .await
            .expect("seed rows");
    }

    fn config() -> SqlEndpointConfig {
        let mut c =
            SqlEndpointConfig::from_uri("sql:select 1?db_url=postgres://localhost/test").unwrap();
        c.resolve_defaults();
        c
    }

    #[test]
    fn producer_clone_shares_pool() {
        let p1 = SqlProducer::new(
            config(),
            Arc::new(OnceCell::new()),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        let p2 = p1.clone();
        assert!(Arc::ptr_eq(&p1.pool, &p2.pool));
        assert!(Arc::ptr_eq(&p1.stopped, &p2.stopped));
    }

    #[test]
    fn resolve_query_from_config() {
        let config = config();
        let ex = Exchange::new(Message::default());
        let q = SqlProducer::resolve_query_source(&ex, &config);
        assert_eq!(q, "select 1");
    }

    #[test]
    fn resolve_query_from_header() {
        let mut config = config();
        config.allow_dynamic_query = true;
        let mut msg = Message::default();
        msg.set_header(headers::QUERY, serde_json::json!("select 2"));
        let ex = Exchange::new(msg);
        let q = SqlProducer::resolve_query_source(&ex, &config);
        assert_eq!(q, "select 2");
    }

    #[test]
    fn resolve_query_from_body() {
        let mut config = config();
        config.use_message_body_for_sql = true;
        config.allow_dynamic_query = true;
        let msg = Message::new(Body::Text("select 3".to_string()));
        let ex = Exchange::new(msg);
        let q = SqlProducer::resolve_query_source(&ex, &config);
        assert_eq!(q, "select 3");
    }

    #[test]
    fn resolve_query_header_priority_over_body() {
        let mut config = config();
        config.use_message_body_for_sql = true;
        config.allow_dynamic_query = true;
        let mut msg = Message::new(Body::Text("select from body".to_string()));
        msg.set_header(headers::QUERY, serde_json::json!("select from header"));
        let ex = Exchange::new(msg);
        let q = SqlProducer::resolve_query_source(&ex, &config);
        assert_eq!(q, "select from header");
    }

    #[test]
    fn resolve_query_body_priority_over_config() {
        let mut config = config();
        config.use_message_body_for_sql = true;
        config.allow_dynamic_query = true;
        let msg = Message::new(Body::Text("select from body".to_string()));
        let ex = Exchange::new(msg);
        let q = SqlProducer::resolve_query_source(&ex, &config);
        assert_eq!(q, "select from body");
    }

    // H7: dynamic queries from exchange data must be denied by default.
    // The CamelSql.Query header and body are untrusted (ADR-0032). Reading
    // them as a SQL source is a SQLi vector including DDL. Default is closed.
    #[test]
    fn dynamic_query_denied_by_default() {
        let mut msg = Message::default();
        msg.set_header(headers::QUERY, "DROP TABLE users; --");
        let ex = Exchange::new(msg);

        let mut config = config();
        config.query = "SELECT 1".to_string();
        // allow_dynamic_query defaults to false → header ignored

        let q = SqlProducer::resolve_query_source(&ex, &config);
        // Must return the config query, NOT the header
        assert_eq!(q, "SELECT 1");
    }

    // H7: with explicit opt-in (allow_dynamic_query=true), header takes priority.
    #[test]
    fn dynamic_query_allowed_with_opt_in() {
        let mut msg = Message::default();
        msg.set_header(headers::QUERY, "SELECT 1 FROM users WHERE id = :#id");
        let ex = Exchange::new(msg);

        let mut config = config();
        config.query = "SELECT 1".to_string();
        config.allow_dynamic_query = true;

        let q = SqlProducer::resolve_query_source(&ex, &config);
        // With opt-in, header takes priority
        assert_eq!(q, "SELECT 1 FROM users WHERE id = :#id");
    }

    #[test]
    fn bind_json_null() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::Value::Null];
        let _bound = bind_json_values(query, &values);
        // Compilation test - ensure it binds
    }

    #[test]
    fn bind_json_bool() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::Value::Bool(true)];
        let _bound = bind_json_values(query, &values);
    }

    #[test]
    fn bind_json_number_i64() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::json!(42)];
        let _bound = bind_json_values(query, &values);
    }

    #[test]
    fn bind_json_number_f64() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::json!(std::f64::consts::PI)];
        let _bound = bind_json_values(query, &values);
    }

    #[test]
    fn bind_json_string() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::json!("hello world")];
        let _bound = bind_json_values(query, &values);
    }

    #[test]
    fn bind_json_array() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::json!([1, 2, 3])];
        let _bound = bind_json_values(query, &values);
    }

    #[test]
    fn bind_json_object() {
        let query = sqlx::query("SELECT ?");
        let values = vec![serde_json::json!({"key": "value"})];
        let _bound = bind_json_values(query, &values);
    }

    #[test]
    fn bind_multiple_values() {
        let query = sqlx::query("SELECT ?, ?, ?");
        let values = vec![
            serde_json::json!(1),
            serde_json::json!("test"),
            serde_json::Value::Null,
        ];
        let _bound = bind_json_values(query, &values);
    }

    // Test for Fix 4: expected_update_count config field presence
    #[test]
    fn expected_update_count_validation() {
        // Test that expected_update_count is parsed from URI
        let config = SqlEndpointConfig::from_uri(
            "sql:update t set x=1?db_url=postgres://localhost/test&expectedUpdateCount=5",
        )
        .unwrap();
        assert_eq!(config.expected_update_count, Some(5));

        // Test default (no expected_update_count)
        let config_default = self::config();
        assert_eq!(config_default.expected_update_count, None);

        // Test negative value (should parse)
        let config_neg = SqlEndpointConfig::from_uri(
            "sql:update t set x=1?db_url=postgres://localhost/test&expectedUpdateCount=-1",
        )
        .unwrap();
        assert_eq!(config_neg.expected_update_count, Some(-1));
    }

    // Test for Fix 3: parameters header override logic
    #[test]
    fn parameters_header_override_logic() {
        // Create a PreparedQuery manually
        let mut prepared = PreparedQuery {
            sql: "SELECT * FROM t WHERE id = $1".to_string(),
            bindings: vec![serde_json::json!(42)],
        };

        // Simulate the header override logic
        let header_params = serde_json::json!([99, "extra"]);
        if let Some(arr) = header_params.as_array() {
            prepared.bindings = arr.clone();
        }

        // Verify bindings were overridden
        assert_eq!(prepared.bindings.len(), 2);
        assert_eq!(prepared.bindings[0], serde_json::json!(99));
        assert_eq!(prepared.bindings[1], serde_json::json!("extra"));

        // Test with non-array header (should not override)
        let mut prepared2 = PreparedQuery {
            sql: "SELECT * FROM t WHERE id = $1".to_string(),
            bindings: vec![serde_json::json!(42)],
        };
        let header_non_array = serde_json::json!({"not": "an array"});
        if let Some(arr) = header_non_array.as_array() {
            prepared2.bindings = arr.clone();
        }
        // Should remain unchanged
        assert_eq!(prepared2.bindings.len(), 1);
        assert_eq!(prepared2.bindings[0], serde_json::json!(42));
    }

    #[tokio::test]
    async fn execute_select_one_sets_body_and_row_count() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:select id, name from items order by id?db_url=sqlite::memory:&outputType=SelectOne",
        )
        .unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "select id, name from items order by id".to_string(),
            bindings: vec![],
        };
        let mut exchange = Exchange::new(Message::default());

        execute_select(&pool, &prepared, &config, &mut exchange)
            .await
            .expect("select one");

        assert_eq!(exchange.input.header(headers::ROW_COUNT), Some(&json!(2)));
        assert_eq!(
            exchange.input.body,
            Body::Json(json!({"id": 1, "name": "a"}))
        );
    }

    #[tokio::test]
    async fn execute_stream_list_materializes_ndjson() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:select id from items order by id?db_url=sqlite::memory:&outputType=StreamList",
        )
        .unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "select id from items order by id".to_string(),
            bindings: vec![],
        };
        let mut exchange = Exchange::new(Message::default());

        execute_select(&pool, &prepared, &config, &mut exchange)
            .await
            .expect("stream list");

        let bytes = exchange
            .input
            .body
            .clone()
            .into_bytes(1024)
            .await
            .expect("stream bytes");
        let text = String::from_utf8(bytes.to_vec()).expect("utf8");
        assert!(text.contains("{\"id\":1}"));
        assert!(text.contains("{\"id\":2}"));
        assert_eq!(exchange.input.header(headers::ROW_COUNT), None);

        // The exhausted stream must re-pool its connection: on a
        // `max_connections=1` SQLite memory database a discarded connection
        // would destroy the database, so this follow-up would fail with
        // "no such table" instead of counting the two seeded rows.
        let rows = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM items")
            .fetch_one(&pool)
            .await
            .expect("the pool must still serve the seeded in-memory database");
        assert_eq!(
            rows, 2,
            "the exhausted StreamList must re-pool its connection: the seeded rows are still visible"
        );
    }

    // A mid-stream failure inside an explicit transaction must release the
    // connection (rolling the transaction back) so the pool stays usable.
    #[tokio::test]
    async fn stream_list_error_releases_connection_and_pool_stays_usable() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:select id from items order by id?db_url=sqlite::memory:&outputType=StreamList",
        )
        .unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "BEGIN IMMEDIATE; INSERT INTO items (id,name) VALUES (9,'x'); select id, name from items order by id; INSERT INTO items (id,name) VALUES (1,'dup')".to_string(),
            bindings: vec![],
        };
        let mut exchange = Exchange::new(Message::default());

        // The stream is lazy: the SELECT itself succeeds.
        execute_select(&pool, &prepared, &config, &mut exchange)
            .await
            .expect("stream list");

        let err = exchange
            .input
            .body
            .clone()
            .into_bytes(1024)
            .await
            .expect_err("drain must fail on the duplicate INSERT");
        assert!(
            err.to_string().contains("UNIQUE"),
            "error must be preserved, got: {}",
            err
        );

        // The connection goes back to the pool.
        assert_eq!(pool.size(), 1, "connection must be kept in the pool");

        let mut select_config = SqlEndpointConfig::from_uri(
            "sql:select id from items order by id?db_url=sqlite::memory:&outputType=SelectList",
        )
        .unwrap();
        select_config.resolve_defaults();
        let select_prepared = PreparedQuery {
            sql: "select id from items order by id".to_string(),
            bindings: vec![],
        };
        let mut ex2 = Exchange::new(Message::default());

        tokio::time::timeout(
            Duration::from_secs(2),
            execute_select(&pool, &select_prepared, &select_config, &mut ex2),
        )
        .await
        .expect("follow-up select timed out on a poisoned connection")
        .expect("follow-up select failed on a poisoned connection");

        // The rolled-back row 9 is absent: only rows 1 and 2 remain.
        assert_eq!(ex2.input.header(headers::ROW_COUNT), Some(&json!(2)));
    }

    #[tokio::test]
    async fn execute_modify_expected_update_count_mismatch_returns_error() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:update items set done=1 where id = #?db_url=sqlite::memory:&expectedUpdateCount=2",
        )
        .unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "update items set done=1 where id = $1".to_string(),
            bindings: vec![json!(1)],
        };
        let mut exchange = Exchange::new(Message::default());

        let err = execute_modify(&pool, &prepared, &config, &mut exchange)
            .await
            .expect_err("must fail due expected row count mismatch");
        assert!(err.to_string().contains("Expected 2 rows affected, got 1"));
    }

    #[tokio::test]
    async fn execute_batch_rollback_when_any_item_fails_expected_count() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:update items set done=1 where id = #?db_url=sqlite::memory:&batch=true&expectedUpdateCount=1",
        )
        .unwrap();
        config.resolve_defaults();

        let mut exchange = Exchange::new(Message::new(Body::Json(json!([[1], [999]]))));

        let err = execute_batch(&pool, &config, &mut exchange)
            .await
            .expect_err("second batch item should fail expectedUpdateCount");
        assert!(
            err.to_string()
                .contains("Batch item 1: expected 1 rows affected, got 0")
        );

        let row = sqlx::query("select done from items where id = 1")
            .fetch_one(&pool)
            .await
            .expect("query row");
        let done: i64 = sqlx::Row::try_get(&row, 0).expect("done column");
        assert_eq!(done, 0, "transaction must rollback first update");
    }

    // A multi-statement script that opens a transaction and then fails must
    // not leave that transaction open on the pooled connection.
    #[tokio::test]
    async fn failing_manual_begin_does_not_poison_the_pool() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri("sql:x?db_url=sqlite::memory:").unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "BEGIN IMMEDIATE; INSERT INTO items (id,name) VALUES (9,'x'); INSERT INTO items (id,name) VALUES (9,'y'); COMMIT;".to_string(),
            bindings: vec![],
        };
        let mut exchange = Exchange::new(Message::default());

        let err = execute_modify(&pool, &prepared, &config, &mut exchange)
            .await
            .expect_err("duplicate id inside the open transaction must fail");
        assert!(!err.to_string().is_empty(), "error message must be present");

        let mut select_config = SqlEndpointConfig::from_uri(
            "sql:select id from items order by id?db_url=sqlite::memory:&outputType=SelectList",
        )
        .unwrap();
        select_config.resolve_defaults();
        let select_prepared = PreparedQuery {
            sql: "select id from items order by id".to_string(),
            bindings: vec![],
        };
        let mut ex2 = Exchange::new(Message::default());

        tokio::time::timeout(
            Duration::from_secs(2),
            execute_select(&pool, &select_prepared, &select_config, &mut ex2),
        )
        .await
        .expect("follow-up select timed out on a poisoned connection")
        .expect("follow-up select failed on a poisoned connection");

        // The rolled-back row 9 is absent: only rows 1 and 2 remain.
        assert_eq!(ex2.input.header(headers::ROW_COUNT), Some(&json!(2)));
    }

    // A failing statement outside any explicit transaction must keep its
    // error and leave the pool usable (connection returned, not discarded).
    #[tokio::test]
    async fn failed_statement_without_transaction_keeps_error_and_pool_usable() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri("sql:x?db_url=sqlite::memory:").unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "INSERT INTO items (id,name) VALUES (1,'dup')".to_string(),
            bindings: vec![],
        };
        let mut exchange = Exchange::new(Message::default());

        let err = execute_modify(&pool, &prepared, &config, &mut exchange)
            .await
            .expect_err("duplicate primary key must fail");
        assert!(
            err.to_string().contains("Query execution failed"),
            "error must be preserved, got: {}",
            err
        );
        // Benign rollback: the connection goes back to the pool.
        assert_eq!(pool.size(), 1, "connection must be kept in the pool");

        let mut select_config = SqlEndpointConfig::from_uri(
            "sql:select id from items order by id?db_url=sqlite::memory:&outputType=SelectList",
        )
        .unwrap();
        select_config.resolve_defaults();
        let select_prepared = PreparedQuery {
            sql: "select id from items order by id".to_string(),
            bindings: vec![],
        };
        let mut ex2 = Exchange::new(Message::default());

        tokio::time::timeout(
            Duration::from_secs(2),
            execute_select(&pool, &select_prepared, &select_config, &mut ex2),
        )
        .await
        .expect("follow-up select timed out")
        .expect("follow-up select failed");

        assert_eq!(ex2.input.header(headers::ROW_COUNT), Some(&json!(2)));
    }

    // A failing SELECT must keep its error and leave the pool usable.
    #[tokio::test]
    async fn failing_select_keeps_error_and_pool_usable() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config =
            SqlEndpointConfig::from_uri("sql:x?db_url=sqlite::memory:&outputType=SelectList")
                .unwrap();
        config.resolve_defaults();

        let prepared = PreparedQuery {
            sql: "SELECT * FROM items_missing_table".to_string(),
            bindings: vec![],
        };
        let mut exchange = Exchange::new(Message::default());

        let err = execute_select(&pool, &prepared, &config, &mut exchange)
            .await
            .expect_err("missing table must fail");
        assert!(
            err.to_string().contains("Query execution failed"),
            "error must be preserved, got: {}",
            err
        );
        assert_eq!(pool.size(), 1, "connection must be kept in the pool");

        let select_prepared = PreparedQuery {
            sql: "select id from items order by id".to_string(),
            bindings: vec![],
        };
        let mut ex2 = Exchange::new(Message::default());

        tokio::time::timeout(
            Duration::from_secs(2),
            execute_select(&pool, &select_prepared, &config, &mut ex2),
        )
        .await
        .expect("follow-up select timed out")
        .expect("follow-up select failed");

        assert_eq!(ex2.input.header(headers::ROW_COUNT), Some(&json!(2)));
    }

    #[test]
    fn classify_db_message_is_fail_closed() {
        assert!(matches!(
            classify_db_message(SQLITE_NO_ACTIVE_TRANSACTION),
            RollbackDisposition::Keep
        ));
        assert!(matches!(
            classify_db_message("SQLITE_ERROR: cannot rollback - no transaction is active"),
            RollbackDisposition::Discard
        ));
        assert!(matches!(
            classify_db_message("cannot rollback - no transaction is active!!"),
            RollbackDisposition::Discard
        ));
        assert!(matches!(
            classify_db_message(""),
            RollbackDisposition::Discard
        ));
    }

    #[test]
    fn rollback_error_classifier_rejects_non_database_errors() {
        let err = sqlx::Error::Protocol(
            "cannot rollback - no transaction is active (context)".to_string(),
        );
        assert!(matches!(
            classify_rollback_error(&err),
            RollbackDisposition::Discard
        ));
    }

    #[tokio::test]
    async fn cleanup_guard_discards_when_armed_keeps_when_disarmed() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        // Bounded acquire (lint-unbounded-wait): a wedged pool must fail the test
        // instead of parking it.
        let conn = tokio::time::timeout(std::time::Duration::from_secs(10), pool.acquire())
            .await
            .expect("acquire timed out after 10s")
            .expect("acquire connection");
        let guard = DiscardOnDrop(Some(conn));
        drop(guard);
        assert_eq!(pool.size(), 0, "armed guard must discard the connection");

        let conn = tokio::time::timeout(std::time::Duration::from_secs(10), pool.acquire())
            .await
            .expect("acquire timed out after 10s")
            .expect("acquire connection");
        let guard = DiscardOnDrop(Some(conn));
        let conn = guard.disarm();
        drop(conn);
        assert_eq!(pool.size(), 1, "disarmed guard must keep the connection");
    }

    // --- Phase B hardening tests ---

    // SQL-001: Direct producer construction without resolve_defaults does not panic.
    // The producer defensively calls resolve_defaults() during pool init, so the pool
    // fields get resolved. This test verifies no panic occurs and the pool initializes.
    #[tokio::test]
    async fn producer_no_panic_without_prior_resolve_defaults() {
        // Create config without calling resolve_defaults() — pool fields are None
        let config = SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
        assert!(config.max_connections.is_none());

        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            // Noop runtime: pool-init retries now record per-attempt
            // telemetry by design, which the panic runtime would reject.
            std::sync::Arc::new(camel_component_api::test_support::NoopRuntimeObservability),
            "sql-producer-test-route",
        );
        let exchange = Exchange::new(Message::default());

        // Should NOT panic — producer calls resolve_defaults() defensively
        let result = producer.call(exchange).await;
        assert!(
            result.is_ok(),
            "Producer should initialize pool without panic, got: {:?}",
            result
        );
    }

    // SQL-001: Pool init returns CamelError::Config when pool params cannot be resolved
    #[tokio::test]
    async fn producer_pool_init_returns_config_error_for_invalid_db() {
        // Create config with an invalid db_url that will fail to connect.
        // Disable retry for this test — the purpose is to verify error handling
        // on a known-bad connect, not to exercise the retry loop.
        let mut config = SqlEndpointConfig::from_uri(
            "sql:select 1?db_url=postgres://nonexistent-host:5432/nonexistent_db&retryEnabled=false",
        )
        .unwrap();
        // Set pool params explicitly so resolve_defaults doesn't help with connection
        config.max_connections = Some(1);
        config.min_connections = Some(0);
        config.idle_timeout_secs = Some(300);
        config.max_lifetime_secs = Some(1800);

        let health = Arc::new(RecordingHealth::default());
        let rt: Arc<dyn RuntimeObservability> = Arc::new(RecordingRuntime {
            health: health.clone(),
        });
        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            rt,
            "sql-producer-test-route",
        );
        let exchange = Exchange::new(Message::default());

        let result = producer.call(exchange).await;
        assert!(result.is_err());
        // Error should be EndpointCreationFailed (connection error), not a panic
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains("Failed to connect") || err_msg.contains("database"),
            "Expected connection error, got: {}",
            err_msg
        );
        // Verify force_unhealthy_for_route was also called
        let forced = health.forced.lock().unwrap();
        assert_eq!(
            forced.len(),
            1,
            "expected one force_unhealthy_for_route call"
        );
        assert_eq!(forced[0].0, "sql-producer-test-route");
        assert_eq!(forced[0].1, "g:sql:producer-pool-init");
    }

    // SQL-007: poll_ready returns Ready (pool lazily initialized on first call)
    #[test]
    fn poll_ready_returns_ready_for_uninitialized_pool() {
        let config = {
            let mut c = SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
            c.resolve_defaults();
            c
        };
        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        let result = producer.poll_ready(&mut cx);
        assert!(matches!(result, Poll::Ready(Ok(()))));
    }

    // SQL-007: poll_ready returns error when stopped flag is set
    #[test]
    fn poll_ready_returns_error_when_stopped() {
        let config = {
            let mut c = SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
            c.resolve_defaults();
            c
        };
        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        producer.stop();
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        let result = producer.poll_ready(&mut cx);
        assert!(matches!(result, Poll::Ready(Err(_))));
        let err_msg = match result {
            Poll::Ready(Err(e)) => e.to_string(),
            _ => unreachable!(),
        };
        assert!(err_msg.contains("SQL producer stopped"));
    }

    // SQL-007: poll_ready returns error when pool is closed
    #[tokio::test]
    async fn poll_ready_returns_error_when_pool_closed() {
        let pool = sqlite_pool().await;
        pool.close().await;

        let config = {
            let mut c = SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
            c.resolve_defaults();
            c
        };
        let pool_cell = Arc::new(OnceCell::new());
        pool_cell.set(Arc::new(pool)).unwrap();

        let mut producer = SqlProducer::new(
            config,
            pool_cell,
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        let result = producer.poll_ready(&mut cx);
        assert!(matches!(result, Poll::Ready(Err(_))));
        let err_msg = match result {
            Poll::Ready(Err(e)) => e.to_string(),
            _ => unreachable!(),
        };
        assert!(err_msg.contains("SQL connection pool is closed"));
    }

    // SQL-007: poll_ready returns Ok for healthy initialized pool
    #[tokio::test]
    async fn poll_ready_returns_ok_for_healthy_pool() {
        let pool = sqlite_pool().await;

        let config = {
            let mut c = SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
            c.resolve_defaults();
            c
        };
        let pool_cell = Arc::new(OnceCell::new());
        pool_cell.set(Arc::new(pool)).unwrap();

        let mut producer = SqlProducer::new(
            config,
            pool_cell,
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        let result = producer.poll_ready(&mut cx);
        assert!(matches!(result, Poll::Ready(Ok(()))));
    }

    // SQL-008: stop() closes the pool
    #[tokio::test]
    async fn test_sql_stop_closes_pool() {
        let pool = sqlite_pool().await;

        let config = {
            let mut c = SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
            c.resolve_defaults();
            c
        };
        let pool_cell = Arc::new(OnceCell::new());
        pool_cell.set(Arc::new(pool.clone())).unwrap();

        let producer = SqlProducer::new(
            config,
            pool_cell.clone(),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        assert!(!pool.is_closed(), "Pool should be open before stop");

        producer.stop();

        // Allow background close task to complete
        tokio::time::sleep(Duration::from_millis(100)).await;

        assert!(
            pool.is_closed(),
            "Pool should be closed after producer.stop()"
        );

        // Subsequent poll_ready should fail
        let mut producer2 = SqlProducer::new(
            {
                let mut c =
                    SqlEndpointConfig::from_uri("sql:select 1?db_url=sqlite::memory:").unwrap();
                c.resolve_defaults();
                c
            },
            pool_cell.clone(),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        let mut cx = Context::from_waker(futures::task::noop_waker_ref());
        let result = producer2.poll_ready(&mut cx);
        assert!(
            matches!(result, Poll::Ready(Err(_))),
            "poll_ready should fail after pool closed"
        );
    }

    // SQL-004: use_placeholder=false skips template parsing
    #[tokio::test]
    async fn use_placeholder_false_executes_raw_sql() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:select id, name from items order by id?db_url=sqlite::memory:&usePlaceholder=false",
        )
        .unwrap();
        config.resolve_defaults();
        assert!(!config.use_placeholder);

        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        // Pre-initialize the pool so we don't hit the pool init path
        producer.pool.set(Arc::new(pool.clone())).unwrap();

        let exchange = Exchange::new(Message::default());
        let result = producer.call(exchange).await;
        assert!(result.is_ok());
        let exchange = result.unwrap();
        // Should return results, not rowsAffected
        assert!(matches!(exchange.input.body, Body::Json(_)));
    }

    // SQL-004: use_placeholder=true (default) processes placeholders normally
    #[tokio::test]
    async fn use_placeholder_true_processes_placeholders() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut config = SqlEndpointConfig::from_uri(
            "sql:select id, name from items where id = #?db_url=sqlite::memory:",
        )
        .unwrap();
        config.resolve_defaults();
        assert!(config.use_placeholder);

        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            test_rt(),
            "sql-producer-test-route",
        );
        producer.pool.set(Arc::new(pool.clone())).unwrap();

        let msg = Message::new(Body::Json(json!([1])));
        let exchange = Exchange::new(msg);
        let result = producer.call(exchange).await;
        assert!(result.is_ok());
    }

    /// Regression: max_attempts=N → exactly N invocations (caught OpenSearch off-by-one 1f5c4c2a).
    /// Replicates the exact retry loop from SqlProducer::start() (producer.rs:161-185):
    ///   attempt starts at 0, incremented at top, should_retry(attempt), delay_for(attempt-1)
    #[tokio::test]
    async fn retry_loop_invokes_operation_exactly_max_attempts_times() {
        use camel_component_api::NetworkRetryPolicy;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        let policy = NetworkRetryPolicy {
            max_attempts: 3,
            initial_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
            multiplier: 1.0,
            ..NetworkRetryPolicy::default()
        };

        let calls = Arc::new(AtomicU32::new(0));
        let calls_clone = Arc::clone(&calls);

        let mut attempt: u32 = 0;
        let _result: Result<(), ()> = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                attempt += 1;
                calls_clone.fetch_add(1, Ordering::SeqCst);
                let op_result: Result<(), ()> = Err(());
                match op_result {
                    Ok(v) => break Ok(v),
                    Err(_) if policy.should_retry(attempt) => {
                        let delay = policy.delay_for(attempt - 1);
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    Err(_) => break Err(()),
                }
            }
        })
        .await
        .expect("retry loop must finish within 30s");

        assert_eq!(
            calls.load(Ordering::SeqCst),
            3,
            "max_attempts=3 must yield exactly 3 invocations"
        );
    }

    // ── ADR-0012 (g) regression tests ──────────────────────────────────

    /// Regression: producer pool init failure calls force_unhealthy_for_route
    /// with correct route_id + name "g:sql:producer-pool-init" + non-empty reason.
    #[tokio::test]
    async fn producer_pool_init_failure_calls_force_unhealthy_for_route() {
        let health = Arc::new(RecordingHealth::default());
        let rt: Arc<dyn RuntimeObservability> = Arc::new(RecordingRuntime {
            health: health.clone(),
        });

        let mut config = SqlEndpointConfig::from_uri(
            "sql:select 1?db_url=postgres://nonexistent-host:5432/nonexistent_db&retryEnabled=false",
        )
        .unwrap();
        config.max_connections = Some(1);
        config.min_connections = Some(0);
        config.idle_timeout_secs = Some(300);
        config.max_lifetime_secs = Some(1800);

        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            rt,
            "sql-producer-test-route",
        );
        let exchange = Exchange::new(Message::default());

        let result = producer.call(exchange).await;
        assert!(result.is_err());

        let forced = health.forced.lock().unwrap();
        assert_eq!(
            forced.len(),
            1,
            "expected one force_unhealthy_for_route call"
        );
        assert_eq!(forced[0].0, "sql-producer-test-route");
        assert_eq!(forced[0].1, "g:sql:producer-pool-init");
        assert!(!forced[0].2.is_empty(), "reason should be non-empty");
    }

    // H7: from_uri must default allow_dynamic_query to false when the
    // URI does not include the allowDynamicQuery parameter.
    #[test]
    fn sql_allow_dynamic_query_defaults_false_from_uri() {
        let config =
            SqlEndpointConfig::from_uri("sql:query?datasource=mydb&query=SELECT+1").unwrap();
        assert!(!config.allow_dynamic_query);
    }

    // ── Borrowed-connection executor + shared batch planner ─────────────

    /// One `DbHandle` lends the connection one mutable borrow at a time: two
    /// sequential lends both run, and the second only compiles because the
    /// first borrow ended. Two concurrent lends are a compile error by
    /// construction.
    #[tokio::test]
    async fn dbhandle_lends_one_mutable_borrow() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut conn = acquire_connection(&pool)
            .await
            .expect("acquire one pooled connection");
        let mut db = DbHandle::new(&mut conn);

        let rows = sqlx::query("select id from items order by id")
            .fetch_all(db.lend())
            .await
            .expect("first lend executes on the connection");
        let total = sqlx::query("select count(*) from items")
            .fetch_one(db.lend())
            .await
            .expect("second lend executes on the same connection");

        assert_eq!(rows.len(), 2, "the lent connection sees the seeded rows");
        let count: i64 = sqlx::Row::try_get(&total, 0).expect("count column");
        assert_eq!(count, 2);
    }

    /// The req-12 planner clause: one batch whose items resolve to DISTINCT
    /// texts (two `in (:list)` expansions with different placeholder counts
    /// plus a third, different bind shape) is planned together, with one
    /// whole-batch decision before item 0 executes.
    ///
    /// SQLite reports parameter COUNTS, not kinds, so this connection has no
    /// usable description and the planner returns the alias decision; the
    /// described per-shape path is covered by the `bind_kinds` decision-layer
    /// tests (and the PostgreSQL sql-binds lane).
    #[tokio::test]
    async fn plan_batch_binds_plans_whole_batch_on_one_transaction() {
        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let mut conn = acquire_connection(&pool)
            .await
            .expect("acquire one pooled connection");
        let mut tx = conn.begin().await.expect("begin the batch transaction");

        let items = vec![
            (
                "select id from items where id in ($1, $2)".to_string(),
                vec![json!(1), json!(2)],
            ),
            (
                "select id from items where id in ($1, $2, $3)".to_string(),
                vec![json!(1), json!(2), json!(3)],
            ),
            (
                "update items set done = $1 where id = $2".to_string(),
                vec![json!(1.5), json!(1)],
            ),
        ];

        let plan = plan_batch_binds(&mut tx, &items)
            .await
            .expect("one plan covers the whole batch");

        let targets = match plan {
            BatchPlan::Aliased { targets } => targets,
            BatchPlan::Named { .. } => {
                panic!("SQLite has no described parameter kinds, expected the alias decision")
            }
        };
        assert_eq!(
            targets.len(),
            items.len(),
            "the single decision covers every item"
        );

        // One message-wide scan: a per-shape scan could loosen the
        // float-wins rule at a shared position.
        let rows: Vec<&[serde_json::Value]> = items
            .iter()
            .map(|(_, bindings)| bindings.as_slice())
            .collect();
        let message_scan = crate::bind_kinds::scan_bind_targets(&rows);
        assert_eq!(
            message_scan,
            vec![
                Some(BindTarget::F64),
                Some(BindTarget::I64),
                Some(BindTarget::I64),
            ],
            "the widest expansion and the float position drive the scan"
        );
        for item_targets in &targets {
            assert_eq!(
                item_targets, &message_scan,
                "the unusable shapes all run on the message-wide scan"
            );
        }

        // The whole-batch decision was computed before item 0 executed:
        // planning wrote nothing, so the transaction still holds exactly the
        // seeded rows.
        let count: i64 = sqlx::query_scalar("select count(*) from items")
            .fetch_one(&mut *tx)
            .await
            .expect("count on the batch transaction");
        assert_eq!(count, 2, "planning must not execute any statement");
        tx.rollback()
            .await
            .expect("roll back the planning transaction");
    }

    /// sql-managed-join 5.1: `Managed` on a producer outside any transacted
    /// block fails typed `ManagedOutsideBlock` and never reaches the pool path
    /// — no silent auto-commit, no fallback warning. (Reproduction 1.1
    /// flipped: this used to run and auto-commit.)
    #[tracing_test::traced_test]
    #[tokio::test]
    async fn managed_producer_outside_a_block_fails_typed() {
        use camel_component_api::Endpoint as _;

        let pool = sqlite_pool().await;
        seed_items_table(&pool).await;

        let uri =
            "sql:insert into items (id, name, done) values (3, 'c', 0)?db_url=sqlite::memory:";
        let mut config = SqlEndpointConfig::from_uri(uri).expect("sqlite insert URI parses");
        config.resolve_defaults();
        config.transaction_mode = TransactionMode::Managed;
        let endpoint = crate::endpoint::SqlEndpoint::new(uri.to_string(), config);
        endpoint
            .pool
            .set(Arc::new(pool.clone()))
            .expect("fresh endpoint pool cell accepts the fixture pool");

        let mut producer = endpoint
            .create_producer(test_rt(), &camel_component_api::ProducerContext::new())
            .expect("endpoint builds the producer");
        let exchange = Exchange::new(Message::default());

        let result = producer.call(exchange).await;
        match result {
            Err(CamelError::Transaction(TransactionError::ManagedOutsideBlock { uri })) => {
                assert_eq!(
                    uri, "sql:insert into items (id, name, done) values (3, 'c', 0)?[redacted]",
                    "the typed error names the endpoint URI, redacted"
                );
            }
            other => panic!("expected typed ManagedOutsideBlock, got: {other:?}"),
        }
        assert!(
            !logs_contain("transactionManager"),
            "the deleted warn-and-continue fallback must not resurface"
        );

        let rows: i64 = sqlx::query_scalar("select count(*) from items where id = 3")
            .fetch_one(&pool)
            .await
            .expect("count the fixture rows");
        assert_eq!(rows, 0, "the statement must not run outside a block");
    }

    // ── sqltrans-exec 1.4: joined-step producer fixtures ──────────────────

    use crate::session::ExecFuture;
    use crate::session::TxIo;
    use crate::session::TxIoFailure;
    use crate::session::TxTimer;
    use camel_api::branch_concurrency;
    use camel_api::branch_concurrency::BranchConcurrency;
    use camel_api::datasource::DatasourceConfig;
    use camel_api::datasource::DatasourceHandle;
    use camel_api::datasource::GetPoolFuture;
    use camel_api::transaction::TransactionSession;
    use camel_api::transaction::join::BlockSession;
    use tower::ServiceExt;

    /// Minimal backend for building a real [`SqlTxSession`] in the join
    /// tests. Every exec — including the lazy BEGIN — returns
    /// [`TxIoFailure::Lost`] and no connection is lent; admission-failure
    /// tests never reach it, a joined statement surfaces `RollbackUncertain`.
    struct NoopJoinIo;

    impl TxIo for NoopJoinIo {
        fn exec(&mut self, _sql: &'static str) -> ExecFuture<'_> {
            Box::pin(std::future::ready(Err(TxIoFailure::Lost)))
        }

        fn lend(&mut self) -> Option<&mut AnyConnection> {
            None
        }

        fn detach(&mut self) {}

        fn release(self: Box<Self>) {}
    }

    /// Timer on tokio's clock for the join-test sessions.
    struct NoopJoinTimer;

    impl TxTimer for NoopJoinTimer {
        fn now(&self) -> tokio::time::Instant {
            tokio::time::Instant::now()
        }

        fn sleep_until(
            &self,
            deadline: tokio::time::Instant,
        ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(tokio::time::sleep_until(deadline))
        }
    }

    /// A producer whose step carries the joined-step datasource only (no
    /// db_url): the join branch must fail before any pool resolution.
    fn joined_step_producer(route: &str) -> SqlProducer {
        let mut config =
            SqlEndpointConfig::from_uri("sql:insert into t (v) values (1)?datasource=pg")
                .expect("joined step URI parses");
        config.resolve_defaults();
        assert_eq!(config.datasource_name.as_deref(), Some("pg"));
        // Join-path intent: the joined branch is gated on Managed.
        config.transaction_mode = TransactionMode::Managed;
        SqlProducer::new(config, Arc::new(OnceCell::new()), None, test_rt(), route)
    }

    /// A real block session handle for the join tests. A no-op backend whose
    /// every exec — including the lazy BEGIN — returns `TxIoFailure::Lost`;
    /// admission-failure tests never reach it, and a joined statement surfaces
    /// `RollbackUncertain`.
    fn noop_block_session() -> Arc<dyn TransactionSession> {
        Arc::new(SqlTxSession::with_io(
            "pg",
            Box::new(NoopJoinIo),
            Arc::new(NoopJoinTimer),
            Duration::from_millis(50),
            Duration::from_secs(5),
            4,
        ))
    }

    /// Managed joined-step producer on a chosen datasource (no db_url: the
    /// admission failures must return before any pool resolution).
    fn joined_step_producer_on(datasource: &str, route: &str) -> SqlProducer {
        let uri = format!("sql:insert into t (v) values (1)?datasource={datasource}");
        let mut config = SqlEndpointConfig::from_uri(&uri).expect("joined step URI parses");
        config.resolve_defaults();
        assert_eq!(config.datasource_name.as_deref(), Some(datasource));
        config.transaction_mode = TransactionMode::Managed;
        SqlProducer::new(config, Arc::new(OnceCell::new()), None, test_rt(), route)
    }

    // ── host-branch-mode Task 2.5: join-admission matrix in both branch modes ──

    /// Recording `DatasourceCatalog::get_pool` stub for the Auto bullet: it
    /// records the datasource it was asked for and returns a sentinel handle
    /// WITHOUT opening a database. The producer's `AnyPool` downcast rejects
    /// the sentinel, proving the autonomous path ran (no join attempted).
    struct RecordingCatalog {
        calls: Mutex<Vec<String>>,
    }

    impl RecordingCatalog {
        fn new() -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().expect("catalog calls").clone()
        }
    }

    /// Distinct sentinel pool payload: not an `AnyPool`, so no DB is touched.
    struct SentinelPoolHandle;

    impl DatasourceCatalog for RecordingCatalog {
        fn get_config(&self, _name: &str) -> Option<DatasourceConfig> {
            None
        }

        fn get_pool<'a>(&'a self, name: &'a str) -> GetPoolFuture<'a> {
            self.calls
                .lock()
                .expect("catalog calls")
                .push(name.to_owned());
            let handle = DatasourceHandle::new(
                "sentinel-datasource".to_owned(),
                "sentinel".to_owned(),
                Arc::new(SentinelPoolHandle),
            );
            Box::pin(async move { Ok(handle) })
        }

        fn register_factory(
            &self,
            _kind: &str,
            _factory: Arc<dyn camel_api::datasource::PoolFactory>,
        ) -> Result<(), CamelError> {
            Ok(())
        }
    }

    /// Recording backend for the Auto bullet's block session: every session
    /// operation is logged so the test can prove the block session was never
    /// lent, begun, or executed against.
    struct RecordingJoinIo {
        ops: Arc<Mutex<Vec<&'static str>>>,
    }

    impl TxIo for RecordingJoinIo {
        fn exec(&mut self, _sql: &'static str) -> ExecFuture<'_> {
            let ops = Arc::clone(&self.ops);
            Box::pin(async move {
                ops.lock().expect("recording ops").push("exec");
                Err(TxIoFailure::Lost)
            })
        }

        fn lend(&mut self) -> Option<&mut AnyConnection> {
            self.ops.lock().expect("recording ops").push("lend");
            None
        }

        fn detach(&mut self) {}

        fn release(self: Box<Self>) {}
    }

    fn recording_block_session() -> (Arc<dyn TransactionSession>, Arc<Mutex<Vec<&'static str>>>) {
        let ops = Arc::new(Mutex::new(Vec::new()));
        let session = Arc::new(SqlTxSession::with_io(
            "pg",
            Box::new(RecordingJoinIo {
                ops: Arc::clone(&ops),
            }),
            Arc::new(NoopJoinTimer),
            Duration::from_millis(50),
            Duration::from_secs(5),
            4,
        ));
        (session, ops)
    }

    /// Auto-mode producer whose only pool source is the recording catalog
    /// stub: stepping it must take the autonomous path, never the join path.
    fn auto_step_producer_with_catalog(
        route: &str,
        catalog: Arc<dyn DatasourceCatalog>,
    ) -> SqlProducer {
        let mut config =
            SqlEndpointConfig::from_uri("sql:insert into t (v) values (1)?datasource=pg")
                .expect("auto step URI parses");
        config.resolve_defaults();
        assert_eq!(config.datasource_name.as_deref(), Some("pg"));
        config.transaction_mode = TransactionMode::Auto;
        SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            Some(catalog),
            test_rt(),
            route,
        )
    }

    /// Cooperative branch shape: polled on the calling task under the
    /// `Cooperative` scope, so it inherits the block session installed around
    /// the returned future.
    async fn run_cooperative_branch(
        block: BlockSession,
        baked_scope: Option<JoinScope>,
        exchange: Exchange,
        producer: &mut SqlProducer,
    ) -> Result<Exchange, CamelError> {
        let call = async {
            match baked_scope {
                Some(scope) => scope.set(producer.call(exchange)).await,
                None => producer.call(exchange).await,
            }
        };
        branch_concurrency::scope(BranchConcurrency::Cooperative, block.enter(call)).await
    }

    /// Tasks branch shape: a spawned Tokio task (inside the test runtime).
    /// The baked scope is installed INSIDE the spawned future because
    /// task-locals do not cross `tokio::spawn`.
    async fn run_tasks_spawned_branch(
        block: BlockSession,
        baked_scope: Option<JoinScope>,
        exchange: Exchange,
        mut producer: SqlProducer,
    ) -> Result<Exchange, CamelError> {
        branch_concurrency::scope(
            BranchConcurrency::Tasks,
            block.enter(async move {
                tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    tokio::spawn(async move {
                        match baked_scope {
                            Some(scope) => scope.set(producer.call(exchange)).await,
                            None => producer.call(exchange).await,
                        }
                    }),
                )
                .await
                .expect("spawned branch task completes within 5s")
                .expect("spawned branch task completes")
            }),
        )
        .await
    }

    /// Extract the typed `TransactionError` from the result and compare it
    /// DIRECTLY (structural equality) against the expected variant.
    fn assert_join_rejection(
        result: Result<Exchange, CamelError>,
        expected: TransactionError,
        what: &str,
    ) {
        let error = match result {
            Err(CamelError::Transaction(error)) => error,
            Err(other) => panic!("{what}: expected CamelError::Transaction, got {other:?}"),
            Ok(_) => panic!("{what}: expected a typed join admission failure, got Ok"),
        };
        assert_eq!(error, expected, "{what}: typed error mismatch");
    }

    /// Auto-bullet sentinel assertion, separate from the TransactionError
    /// matrix: the recording catalog stub WAS called (the autonomous path
    /// ran) and the block session performed NO lend/join I/O.
    fn assert_autonomous_sentinel_run(
        result: Result<Exchange, CamelError>,
        catalog: &RecordingCatalog,
        ops: &Mutex<Vec<&'static str>>,
        what: &str,
    ) {
        let error = match result {
            Err(error) => error,
            Ok(_) => panic!("{what}: the sentinel pool handle must fail the downcast, not join"),
        };
        assert!(
            matches!(
                &error,
                CamelError::ProcessorError(message) if message.contains("failed to downcast handle")
            ),
            "{what}: the Auto step must run the autonomous catalog path, got {error:?}"
        );
        assert_eq!(
            catalog.calls(),
            vec!["pg".to_owned()],
            "{what}: the recording catalog's get_pool stub must be called"
        );
        assert!(
            ops.lock().expect("recording ops").is_empty(),
            "{what}: the Auto step must not lend or execute on the block session"
        );
    }

    /// Runtime producer-level join-admission matrix in both branch shapes
    /// (host-branch-mode Task 2.5). Every cooperative run executes under
    /// `BranchConcurrency::Cooperative`; Tasks runs are spawned tasks that
    /// install their baked scope inside the spawned future. No database is
    /// opened: every admission failure returns before any lend or pool path,
    /// and the Auto sentinel assertion uses a recording catalog stub.
    #[tokio::test]
    async fn sql_producer_join_admission_both_modes() {
        // ── COOPERATIVE branch + Managed baked scope DIFFERENT from the block
        // session's scope: session visible, scope mismatch hard-typed.
        let mut producer = joined_step_producer("join-both-coop-scope-mismatch");
        let pool = Arc::clone(&producer.pool);
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let result = run_cooperative_branch(
            block,
            Some(JoinScope::new(2)),
            Exchange::new(Message::default()),
            &mut producer,
        )
        .await;
        assert_join_rejection(
            result,
            TransactionError::JoinScopeMismatch {
                datasource: "pg".to_string(),
                expected_scope: 2,
                found_scope: 1,
            },
            "cooperative branch scope mismatch",
        );
        assert!(
            pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );

        // ── TASKS (spawned) branch + the same step: the block session is
        // absent in the spawned task; the baked scope inside the spawned
        // future reaches the fail-closed admission.
        let producer = joined_step_producer("join-both-tasks-missing-session");
        let pool = Arc::clone(&producer.pool);
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let result = run_tasks_spawned_branch(
            block,
            Some(JoinScope::new(2)),
            Exchange::new(Message::default()),
            producer,
        )
        .await;
        assert_join_rejection(
            result,
            TransactionError::JoinSessionMissing {
                datasource: "pg".to_string(),
            },
            "tasks spawned branch has no block session",
        );
        assert!(
            pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );

        // ── Present session, FOREIGN datasource: the step targets 'audit'
        // while the block session is on 'pg' — JoinSessionMissing in both
        // modes (cooperative session visible, tasks session absent).
        let mut producer = joined_step_producer_on("audit", "join-both-coop-foreign-ds");
        let pool = Arc::clone(&producer.pool);
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let result = run_cooperative_branch(
            block,
            Some(JoinScope::new(1)),
            Exchange::new(Message::default()),
            &mut producer,
        )
        .await;
        assert_join_rejection(
            result,
            TransactionError::JoinSessionMissing {
                datasource: "audit".to_string(),
            },
            "cooperative branch foreign datasource",
        );
        assert!(
            pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );

        let producer = joined_step_producer_on("audit", "join-both-tasks-foreign-ds");
        let pool = Arc::clone(&producer.pool);
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let result = run_tasks_spawned_branch(
            block,
            Some(JoinScope::new(1)),
            Exchange::new(Message::default()),
            producer,
        )
        .await;
        assert_join_rejection(
            result,
            TransactionError::JoinSessionMissing {
                datasource: "audit".to_string(),
            },
            "tasks branch foreign datasource",
        );
        assert!(
            pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );

        // ── Managed with NO baked scope: ManagedOutsideBlock in BOTH modes,
        // including a cooperative branch whose task CAN see the block session.
        let endpoint_uri = "sql:insert into t (v) values (1)?datasource=pg";
        let managed_expected = TransactionError::ManagedOutsideBlock {
            uri: camel_api::redact::redact_url(endpoint_uri),
        };

        let mut producer = joined_step_producer("join-both-coop-managed-no-scope");
        producer.set_endpoint_uri(endpoint_uri);
        let pool = Arc::clone(&producer.pool);
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let result = run_cooperative_branch(
            block,
            None,
            Exchange::new(Message::default()),
            &mut producer,
        )
        .await;
        assert_join_rejection(
            result,
            managed_expected.clone(),
            "cooperative Managed with no baked scope",
        );
        assert!(
            pool.get().is_none(),
            "a Managed step with no baked scope must not initialize the pool"
        );

        let mut producer = joined_step_producer("join-both-tasks-managed-no-scope");
        producer.set_endpoint_uri(endpoint_uri);
        let pool = Arc::clone(&producer.pool);
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let result =
            run_tasks_spawned_branch(block, None, Exchange::new(Message::default()), producer)
                .await;
        assert_join_rejection(
            result,
            managed_expected,
            "tasks Managed with no baked scope",
        );
        assert!(
            pool.get().is_none(),
            "a Managed step with no baked scope must not initialize the pool"
        );

        // ── Auto (no baked scope): ONLY the autonomous path runs — the
        // recording catalog stub is called and the block session performs no
        // lend/join I/O, in BOTH modes. This sentinel assertion is separate
        // from the TransactionError cases above.
        let catalog = Arc::new(RecordingCatalog::new());
        let catalog_dyn: Arc<dyn DatasourceCatalog> = catalog.clone();
        let mut producer = auto_step_producer_with_catalog("join-both-coop-auto", catalog_dyn);
        let pool = Arc::clone(&producer.pool);
        let (session, ops) = recording_block_session();
        let block = BlockSession::new("pg", JoinScope::new(1), session);
        let result = run_cooperative_branch(
            block,
            None,
            Exchange::new(Message::default()),
            &mut producer,
        )
        .await;
        assert_autonomous_sentinel_run(
            result,
            catalog.as_ref(),
            ops.as_ref(),
            "cooperative Auto step",
        );
        assert!(
            pool.get().is_none(),
            "the Auto catalog path must not initialize the endpoint pool cell"
        );

        let catalog = Arc::new(RecordingCatalog::new());
        let catalog_dyn: Arc<dyn DatasourceCatalog> = catalog.clone();
        let producer = auto_step_producer_with_catalog("join-both-tasks-auto", catalog_dyn);
        let pool = Arc::clone(&producer.pool);
        let (session, ops) = recording_block_session();
        let block = BlockSession::new("pg", JoinScope::new(1), session);
        let result =
            run_tasks_spawned_branch(block, None, Exchange::new(Message::default()), producer)
                .await;
        assert_autonomous_sentinel_run(result, catalog.as_ref(), ops.as_ref(), "tasks Auto step");
        assert!(
            pool.get().is_none(),
            "the Auto catalog path must not initialize the endpoint pool cell"
        );
    }

    /// sqltrans-exec 1.4: a baked scope with no `BLOCK_SESSION` in the task
    /// (a joined step polled outside the block body task) fails typed
    /// `JoinSessionMissing` and never initializes the pool — no autocommit.
    #[tokio::test]
    async fn missing_block_session_still_fails_closed() {
        let mut producer = joined_step_producer("join-missing-route");
        let exchange = Exchange::new(Message::default());

        let result = JoinScope::new(7).set(producer.call(exchange)).await;

        match result {
            Err(CamelError::Transaction(TransactionError::JoinSessionMissing { datasource })) => {
                assert_eq!(datasource, "pg");
            }
            Err(error) => panic!("expected typed JoinSessionMissing, got: {error}"),
            Ok(_) => panic!("a joined step without a block session must fail"),
        }
        assert!(
            producer.pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );
    }

    /// sqltrans-exec 1.4: the block session's scope and the step's baked
    /// scope must agree — scope membership is lexical, so a mismatch is the
    /// hard typed `JoinScopeMismatch` naming expected and found ids.
    #[tokio::test]
    async fn joined_step_scope_mismatch_fails_typed() {
        let mut producer = joined_step_producer("join-scope-route");
        let block = BlockSession::new("pg", JoinScope::new(1), noop_block_session());
        let exchange = Exchange::new(Message::default());

        // BLOCK_SESSION carries scope 1; the step is baked with scope 2.
        let result = block
            .enter(JoinScope::new(2).set(producer.call(exchange)))
            .await;

        match result {
            Err(CamelError::Transaction(TransactionError::JoinScopeMismatch {
                datasource,
                expected_scope,
                found_scope,
            })) => {
                assert_eq!(datasource, "pg");
                assert_eq!(expected_scope, 2, "the baked scope is expected");
                assert_eq!(found_scope, 1, "the block session's scope is found");
            }
            Err(error) => panic!("expected typed JoinScopeMismatch, got: {error}"),
            Ok(_) => panic!("a scope-mismatched join must fail"),
        }
        assert!(
            producer.pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );
    }

    /// Producer wrapper that installs the baked scope around the inner call
    /// (the task 1.3 decorator shape). [`JoinScope::set`] installs the scope
    /// while the returned future is polled, so the install lands on the task
    /// that polls the buffer's response future — the caller.
    struct BakedScopeFive<S> {
        inner: S,
    }

    impl<S> Service<Exchange> for BakedScopeFive<S>
    where
        S: Service<Exchange, Response = Exchange, Error = CamelError> + Send + 'static,
        S::Future: Send + 'static,
    {
        type Response = Exchange;
        type Error = CamelError;
        type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            self.inner.poll_ready(cx)
        }

        fn call(&mut self, req: Exchange) -> Self::Future {
            Box::pin(JoinScope::new(5).set(self.inner.call(req)))
        }
    }

    /// No block session exists on any task: the wrapper's baked scope still
    /// travels with the producer across the Buffer hop, so the producer enters
    /// the joined branch and returns the exact missing-session error. A
    /// producer that read the scope in `call()` (on the worker, before the
    /// install) would surface ManagedOutsideBlock instead. No write, no pool.
    #[tokio::test]
    async fn baked_scope_is_present_without_a_block_session() {
        let producer = joined_step_producer("join-buffered-route");
        let pool = Arc::clone(&producer.pool);
        let buffered = tower::buffer::Buffer::new(BakedScopeFive { inner: producer }, 16);
        let exchange = Exchange::new(Message::default());

        // No block session exists anywhere; the wrapper's baked scope is installed
        // while the caller polls the buffered future, so the producer reaches the
        // joined branch's missing-session guard.
        let Err(error) = buffered.oneshot(exchange).await else {
            panic!("a buffered joined step without a block session must fail");
        };
        // tower's Buffer erases the service error into `BoxError`: recover
        // the typed CamelError by downcast.
        let Some(camel_error) = error.downcast_ref::<CamelError>() else {
            panic!("expected a CamelError behind the buffer error: {error}");
        };
        match camel_error {
            CamelError::Transaction(TransactionError::JoinSessionMissing { datasource }) => {
                assert_eq!(datasource, "pg");
            }
            other => panic!("expected typed JoinSessionMissing, got: {other}"),
        }
        assert!(
            pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );
    }

    /// The mission's buffered-layer scenario inside a block: the caller polls
    /// the buffer's response future inside `BlockSession`, so the producer sees
    /// both the block session and the wrapper's baked scope, takes the joined
    /// branch, and dies at the lazy BEGIN instead of on the join guards.
    #[tokio::test]
    async fn buffered_layer_join_does_not_emit_join_session_missing() {
        let producer = joined_step_producer("join-buffered-in-block-route");
        let pool = Arc::clone(&producer.pool);
        let buffered = tower::buffer::Buffer::new(BakedScopeFive { inner: producer }, 16);

        let block = BlockSession::new("pg", JoinScope::new(5), noop_block_session());
        let result = block
            .enter(buffered.oneshot(Exchange::new(Message::default())))
            .await;

        // The noop backend's lazy BEGIN returns `TxIoFailure::Lost`, so
        // `RollbackUncertain` proves the join guards (datasource + scope)
        // passed and the joined statement branch ran. `JoinSessionMissing`
        // and `JoinScopeMismatch` would be different variants.
        let Err(error) = result else {
            panic!("the noop backend's lost BEGIN must fail the statement");
        };
        let Some(camel_error) = error.downcast_ref::<CamelError>() else {
            panic!("expected a CamelError behind the buffer error: {error}");
        };
        match camel_error {
            CamelError::Transaction(TransactionError::RollbackUncertain { datasource }) => {
                assert_eq!(datasource, "pg");
            }
            other => panic!("expected RollbackUncertain from the joined BEGIN, got {other}"),
        }
        assert!(
            pool.get().is_none(),
            "the joined branch must not initialize the pool"
        );
    }

    /// The standalone pin for the join branch: no join cells on the task →
    /// the pool path runs exactly as before (the branch is invisible to
    /// standalone steps; the existing producer suite stays untouched).
    #[tokio::test]
    async fn standalone_producer_pool_path_unchanged() {
        let mut config = SqlEndpointConfig::from_uri(
            "sql:select 1 as v?db_url=sqlite::memory:&outputType=SelectOne",
        )
        .expect("standalone URI parses");
        config.resolve_defaults();
        let mut producer = SqlProducer::new(
            config,
            Arc::new(OnceCell::new()),
            None,
            Arc::new(RecordingRuntime {
                health: Arc::new(RecordingHealth::default()),
            }),
            "standalone-route",
        );
        let exchange = Exchange::new(Message::default());

        let result = producer
            .call(exchange)
            .await
            .expect("the standalone pool path runs");

        assert_eq!(result.input.header(headers::ROW_COUNT), Some(&json!(1)));
        assert_eq!(result.input.body, Body::Json(json!({ "v": 1 })));
        assert!(
            producer.pool.get().is_some(),
            "the pool path initializes the endpoint pool"
        );
    }
}
