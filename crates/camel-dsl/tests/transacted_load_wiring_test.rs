//! Production load-path wiring for `transacted:` blocks (sqltrans, slice 1).
//!
//! The YAML and JSON loaders that bundle boot and `parse_yaml`/`parse_json`
//! funnel through both delegate to
//! `compile_declarative_route_with_stream_cache_threshold`. The production
//! load entries now DEFER the transaction-manager check to route build: a
//! clean block parses `Ok` even when no registry is supplied, and the manager
//! gate (typed `TransactionError::ManagerMissing` naming its datasource)
//! fires when the route is added to a context.
//!
//! This file pins (1) the deferral on both YAML and JSON, (2) the structural
//! and per-arm rejections that still fire at parse, and — added by Task 1.5 —
//! (3) the route-build proofs through a real `CamelContext`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use camel_api::BoxProcessor;
use camel_api::BoxProcessorExt;
use camel_api::CamelError;
use camel_api::TransactionManager;
use camel_api::datasource::{DatasourceCatalog, DatasourceConfig, GetPoolFuture, PoolFactory};
use camel_api::transaction::OpenSessionFuture;
use camel_api::transaction::TransactionError;
use camel_component_api::{
    Component, ComponentContext, Endpoint, ProducerContext, RuntimeObservability,
};
use camel_component_direct::DirectComponent;
use camel_core::CamelContext;
use camel_dsl::{
    SecurityCompileContext, parse_json_with_threshold_and_security,
    parse_yaml_with_threshold_and_security,
};

const TRANSACTED_YAML: &str = r#"
routes:
  - id: tx-route
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - to: "sql:select 1?datasource=pg"
            - to: "sql:insert into t values (1)?datasource=pg"
"#;

const TRANSACTED_JSON: &str = r#"
{
  "routes": [
    {
      "id": "tx-route",
      "from": "direct:start",
      "steps": [
        {
          "transacted": {
            "datasource": "pg",
            "steps": [
              { "to": "sql:select 1?datasource=pg" },
              { "to": "sql:insert into t values (1)?datasource=pg" }
            ]
          }
        }
      ]
    }
  ]
}
"#;

#[test]
fn parse_defers_the_manager_check_when_no_registry_is_supplied() {
    // Both production load entries take the router's `RouteDefinition` list
    // with a clean block: no production registry exists, yet parse must not
    // gate on the manager — route build owns that check.
    let yaml_routes = parse_yaml_with_threshold_and_security(
        TRANSACTED_YAML,
        1024,
        SecurityCompileContext::default(),
    )
    .expect("YAML parse must defer the manager check to route build");
    assert_eq!(yaml_routes.len(), 1, "fixture authors exactly one route");
    assert_eq!(yaml_routes[0].route_id(), "tx-route");

    let json_routes = parse_json_with_threshold_and_security(
        TRANSACTED_JSON,
        1024,
        SecurityCompileContext::default(),
    )
    .expect("JSON parse must defer the manager check to route build");
    assert_eq!(json_routes.len(), 1, "fixture authors exactly one route");
    assert_eq!(json_routes[0].route_id(), "tx-route");
}

#[test]
fn parse_still_rejects_structurally_invalid_blocks() {
    // (a) Parallel split inside the block reaching a joined sql step: the
    // structural validator still rejects it at parse.
    let parallel = r#"
routes:
  - id: tx-parallel-split
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - split:
                expression: body_lines
                parallel: true
                steps:
                  - to: "sql:select 1?datasource=pg&transactionMode=Managed"
"#;
    match parse_yaml_with_threshold_and_security(parallel, 1024, SecurityCompileContext::default())
    {
        Ok(_) => panic!("expected ParallelInBlock at parse, got Ok routes"),
        Err(CamelError::Transaction(TransactionError::ParallelInBlock { step, datasource })) => {
            assert_eq!(step, "split");
            assert_eq!(datasource, "pg");
        }
        Err(other) => panic!("expected ParallelInBlock, got {other:?}"),
    }

    // (b) In-block Managed sql step issuing COMMIT: the per-arm walk rule
    // still rejects it at parse.
    let control_sql = r#"
routes:
  - id: tx-control-sql
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - to: "sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Managed"
"#;
    match parse_yaml_with_threshold_and_security(
        control_sql,
        1024,
        SecurityCompileContext::default(),
    ) {
        Ok(_) => panic!("expected TransactionControlSql at parse, got Ok routes"),
        Err(CamelError::Transaction(TransactionError::TransactionControlSql { .. })) => {}
        Err(other) => panic!("expected TransactionControlSql, got {other:?}"),
    }

    // (c) Malformed block: an unknown key inside `transacted:` is a
    // parser-level authoring error naming the key (variant not asserted).
    let malformed = r#"
routes:
  - id: tx-malformed
    from: direct:start
    steps:
      - transacted:
          dataspell: pg
          steps: []
"#;
    match parse_yaml_with_threshold_and_security(malformed, 1024, SecurityCompileContext::default())
    {
        Ok(_) => panic!("expected the unknown block key 'dataspell' to be rejected"),
        Err(error) => {
            let rendered = format!("{error}");
            assert!(
                rendered.contains("dataspell"),
                "error must name the unknown key: {rendered}"
            );
        }
    }
}

#[test]
fn inline_on_exceptions_clause_rejects_a_transacted_block() {
    // Error-handler lowering keeps only `Processor` steps from a clause, so a
    // transacted block in clause steps would be dropped silently. Parse rejects
    // it with a typed route error naming the clause and pointing at
    // `handled_by`, at any nesting depth — while a per-arm rejection inside the
    // block keeps its precedence.

    // (a) A clean block directly in the clause steps.
    let top_level = r#"
routes:
  - id: tx-inline-clause
    from: direct:start
    error_handler:
      on_exceptions:
        - message_contains: "boom"
          steps:
            - transacted:
                datasource: pg
                steps:
                  - to: "sql:select 1?datasource=pg"
"#;
    match parse_yaml_with_threshold_and_security(top_level, 1024, SecurityCompileContext::default())
    {
        Ok(_) => panic!("expected the inline clause rejection, got Ok routes"),
        Err(CamelError::RouteError(message)) => {
            assert!(
                message.contains("error_handler.on_exceptions"),
                "the rejection must name the clause: {message}"
            );
            assert!(
                message.contains("not supported inline"),
                "the rejection must state the inline ban: {message}"
            );
            assert!(
                message.contains("handled_by"),
                "the rejection must point at handled_by: {message}"
            );
        }
        Err(other) => panic!("expected CamelError::RouteError, got {other:?}"),
    }

    // (b) The block nested inside a filter in the clause: same typed rejection
    // (the scan is depth-independent).
    let nested = r#"
routes:
  - id: tx-inline-clause-nested
    from: direct:start
    error_handler:
      on_exceptions:
        - message_contains: "boom"
          steps:
            - filter:
                simple: "${body} != null"
                steps:
                  - transacted:
                      datasource: pg
                      steps:
                        - to: "sql:select 1?datasource=pg"
"#;
    match parse_yaml_with_threshold_and_security(nested, 1024, SecurityCompileContext::default()) {
        Ok(_) => panic!("expected the nested inline clause rejection, got Ok routes"),
        Err(CamelError::RouteError(message)) => {
            assert!(
                message.contains("error_handler.on_exceptions"),
                "the rejection must name the clause: {message}"
            );
            assert!(
                message.contains("not supported inline"),
                "the rejection must state the inline ban: {message}"
            );
            assert!(
                message.contains("handled_by"),
                "the rejection must point at handled_by: {message}"
            );
        }
        Err(other) => panic!("expected CamelError::RouteError, got {other:?}"),
    }

    // (c) A block whose body issues COMMIT: the per-arm TransactionControlSql
    // rejection fires inside clause-step compilation, before the scan can see
    // the lowered block — precedence is preserved.
    let control_sql = r#"
routes:
  - id: tx-inline-clause-control-sql
    from: direct:start
    error_handler:
      on_exceptions:
        - message_contains: "boom"
          steps:
            - transacted:
                datasource: pg
                steps:
                  - to: "sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Managed"
"#;
    match parse_yaml_with_threshold_and_security(
        control_sql,
        1024,
        SecurityCompileContext::default(),
    ) {
        Ok(_) => panic!("expected TransactionControlSql at parse, got Ok routes"),
        Err(CamelError::Transaction(TransactionError::TransactionControlSql { .. })) => {}
        Err(other) => {
            panic!("expected TransactionControlSql to win over the clause rejection, got {other:?}")
        }
    }
}

const NO_MANAGER_YAML: &str = r#"
routes:
  - id: tx-nope
    from: direct:start
    steps:
      - transacted:
          datasource: nope
          steps:
            - to: "sql:select 1?datasource=nope"
"#;

const AUTO_IN_BLOCK_YAML: &str = r#"
routes:
  - id: tx-auto
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - to: "sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Auto"
"#;

const AUTO_OUTSIDE_BLOCK_YAML: &str = r#"
routes:
  - id: tx-auto-outside
    from: direct:auto-outside
    steps:
      - to: "sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Auto"
"#;

/// Test-only manager for `datasource`.
///
/// Route build resolves and bakes the manager but never opens a session
/// (these tests do not start `direct:start`), so `open_session` only needs a
/// typed error body.
struct StubManager {
    datasource: &'static str,
}

impl TransactionManager for StubManager {
    fn datasource(&self) -> &str {
        self.datasource
    }

    fn open_session(&self) -> OpenSessionFuture<'_> {
        let datasource = self.datasource.to_owned();
        Box::pin(async move { Err(TransactionError::JoinSessionMissing { datasource }) })
    }

    fn acquire_deadline(&self) -> Duration {
        Duration::from_secs(1)
    }
}

/// Catalog serving one postgres URL for `pg`; the load tests never ask for a
/// pool.
struct PgUrlCatalog;

impl DatasourceCatalog for PgUrlCatalog {
    fn get_config(&self, name: &str) -> Option<DatasourceConfig> {
        (name == "pg").then(|| DatasourceConfig {
            db_url: "postgres://localhost/pg".to_string(),
            provider: Some("sqlx".to_string()),
            max_connections: Some(5),
            min_connections: Some(1),
            idle_timeout_secs: None,
            max_lifetime_secs: None,
            ssl_mode: None,
            ssl_root_cert: None,
            ssl_cert: None,
            ssl_key: None,
            extra: HashMap::new(),
        })
    }

    fn get_pool<'a>(&'a self, _name: &'a str) -> GetPoolFuture<'a> {
        Box::pin(async { Err(CamelError::RouteError("not used by load tests".into())) })
    }

    fn register_factory(
        &self,
        _kind: &str,
        _factory: Arc<dyn PoolFactory>,
    ) -> Result<(), CamelError> {
        Err(CamelError::RouteError("not used by load tests".into()))
    }
}

/// Producer-only `sql:` double: route build resolves the endpoint, so the
/// scheme must exist, but no producer is ever polled by these tests.
struct StubSqlComponent;

impl Component for StubSqlComponent {
    fn scheme(&self) -> &str {
        "sql"
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(StubSqlEndpoint {
            uri: uri.to_string(),
        }))
    }
}

struct StubSqlEndpoint {
    uri: String,
}

impl Endpoint for StubSqlEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn camel_component_api::Consumer>, CamelError> {
        Err(CamelError::EndpointCreationFailed(
            "stub sql endpoint is producer-only".into(),
        ))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Ok(BoxProcessor::from_fn(|exchange| {
            Box::pin(async move { Ok(exchange) })
        }))
    }
}

/// Context accepting a transacted block on `pg`: the two components route
/// build resolves, the manager the gate needs, and the URL catalog the walk
/// reads.
async fn accepting_context() -> CamelContext {
    let mut ctx = CamelContext::builder()
        .build()
        .await
        .expect("test context builds");
    ctx.register_component(DirectComponent::new());
    ctx.register_component(StubSqlComponent);
    ctx.register_transaction_manager("pg", Arc::new(StubManager { datasource: "pg" }))
        .expect("the pg manager is registered once");
    ctx.install_datasource_catalog(Arc::new(PgUrlCatalog))
        .expect("one datasource catalog per context");
    ctx
}

#[tokio::test]
async fn route_build_accepts_a_registered_datasource() {
    let ctx = accepting_context().await;

    let mut definitions = parse_yaml_with_threshold_and_security(
        TRANSACTED_YAML,
        1024,
        SecurityCompileContext::default(),
    )
    .expect("parse defers the manager gate to route build");
    assert_eq!(definitions.len(), 1, "fixture authors exactly one route");

    ctx.add_route_definition(definitions.remove(0))
        .await
        .expect("a block whose manager is registered must build");

    let status = ctx
        .runtime_route_status("tx-route")
        .await
        .expect("route status is queryable");
    assert_eq!(
        status.as_deref(),
        Some("Registered"),
        "the accepted route must be registered in the runtime"
    );
}

#[tokio::test]
async fn route_build_fails_closed_for_a_datasource_without_a_manager() {
    // No components: the registration walk resolves the block datasource
    // before it resolves any step endpoint.
    let ctx = CamelContext::builder()
        .build()
        .await
        .expect("test context builds");

    let mut definitions = parse_yaml_with_threshold_and_security(
        NO_MANAGER_YAML,
        1024,
        SecurityCompileContext::default(),
    )
    .expect("parse defers the manager gate to route build");
    assert_eq!(definitions.len(), 1, "fixture authors exactly one route");

    let error = ctx
        .add_route_definition(definitions.remove(0))
        .await
        .expect_err("route build must fail closed without a registered manager");
    match &error {
        CamelError::Transaction(TransactionError::ManagerMissing { datasource }) => {
            assert_eq!(datasource.as_str(), "nope");
        }
        other => panic!("expected ManagerMissing, got {other:?}"),
    }
    assert!(
        format!("{error}").contains("nope"),
        "the rendered error must name the datasource: {error}"
    );
}

#[tokio::test]
async fn auto_mode_is_unaffected_by_the_gate_move() {
    let ctx = accepting_context().await;

    // In-block Auto step carrying transaction-control text: the per-arm
    // guards stay off Auto, so both phases accept it.
    let mut definitions = parse_yaml_with_threshold_and_security(
        AUTO_IN_BLOCK_YAML,
        1024,
        SecurityCompileContext::default(),
    )
    .expect("an in-block Auto step must parse");
    assert_eq!(definitions.len(), 1, "fixture authors exactly one route");
    ctx.add_route_definition(definitions.remove(0))
        .await
        .expect("an in-block Auto step must build");

    // Out-of-block Auto step on the same context: no block, no join, no gate.
    let mut definitions = parse_yaml_with_threshold_and_security(
        AUTO_OUTSIDE_BLOCK_YAML,
        1024,
        SecurityCompileContext::default(),
    )
    .expect("an out-of-block Auto step must parse");
    assert_eq!(definitions.len(), 1, "fixture authors exactly one route");
    ctx.add_route_definition(definitions.remove(0))
        .await
        .expect("an out-of-block Auto step must build");
}
