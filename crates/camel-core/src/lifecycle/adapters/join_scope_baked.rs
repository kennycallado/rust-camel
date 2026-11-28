//! Lexical scope baking for joined sql steps (sqltrans-exec 1.3).
//!
//! A `transacted { datasource }` block bakes ONE compile-time
//! [`JoinScope`] into its running segment (task 1.2). This module gives the
//! block's joined sql steps the matching half: a tiny producer decorator,
//! [`JoinScopeBaked`], that installs the block's scope on the response
//! future of every call through [`JoinScope::set`] — the join module's
//! scope-enter helper — before awaiting the inner producer. At runtime the
//! sql producer reads both cells (its baked [`JoinScope`] here, the block's
//! `camel_api::transaction::join::BlockSession` from the segment) and only
//! joins on equality; this wrapper carries the load-time half of that
//! handshake onto the task that actually polls the producer.
//!
//! # Placement: at the producer, inside any layer
//!
//! The decorator wraps the resolved producer service BEFORE body coercion
//! and layer composition:
//!
//! - `To` — the producer resolved in
//!   [`super::step_compilers::endpoints`] `compile_to` is wrapped, so the
//!   innermost node of the compiled process carries the scope;
//! - `LayeredTo` — the producer is wrapped before the `LayerFactory`
//!   composes its layer, so the decorator travels with the producer. A
//!   `tower::buffer::Buffer` worker runs the wrapper's synchronous `call`
//!   on its own task but returns the inner response future to the caller,
//!   which polls it; [`JoinScope::set`] installs the scope while that
//!   future is polled, so the scope lands on the caller task;
//! - `Enrich` — the producer resolved for the enrichment strategy is
//!   wrapped before `EnrichService` composes it.
//!
//! # Wrap condition
//!
//! [`bake_join_scope`] wraps when the compilation context sits inside a
//! transacted block (`CompilationContext::transacted_block` is `Some`) AND
//! the step's effective URI passes [`joined_sql_uri`]: scheme `sql:` with a
//! `datasource` parameter equal to the block datasource AND
//! `transactionMode=Managed` (sql-managed-join) — only a Managed endpoint
//! joins the block-owned transaction and needs the scope baked. Unwrapped
//! steps keep the pool path, unchanged.
//!
//! # Intercept semantics
//!
//! Membership is judged by the FINAL URI the send compiles through: the
//! `To`/`LayeredTo` arms substitute `SkipTo` targets before
//! `compile_to`/`compile_to_layered`, so a `SkipTo` landing on a joined
//! sql URI inside a block IS wrapped. A `DivertCopyTo` diversion wraps only
//! the real send; its copy stage composes a different producer for a target
//! outside the block and stays unwrapped.
//!
//! # Wrap-set completeness note
//!
//! The wrap set equals the load walk's joined-step URI set minus two steps:
//! `WireTap` (rejected at load with `WireTapInBlock`, so no wrap site is
//! reachable) and `PollEnrich` (`camel-component-sql` exposes no polling
//! consumer, so load fails `EndpointCreationFailed` before a producer
//! exists). Children of structural EIPs inherit the block context
//! transitively: the `Transacted` arm compiles them through
//! [`CompilationContext::compile_children`], which passes `self` down.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use camel_api::transaction::join::JoinScope;
use camel_api::{BoxProcessor, CamelError, Exchange};
use tower::Service;

use super::step_compilers::CompilationContext;

/// Producer decorator that installs a baked [`JoinScope`] on the response
/// future of the inner call (sqltrans-exec 1.3).
///
/// `Clone` is structural: a cloned wrapper carries the same baked scope, so
/// clones of the compiled step (and handoffs to worker tasks) keep the
/// scope with the producer rather than with the route task.
#[derive(Clone)]
pub(crate) struct JoinScopeBaked {
    inner: BoxProcessor,
    scope: JoinScope,
}

impl JoinScopeBaked {
    /// Wrap `inner` so every call installs `scope` as the current
    /// [`JoinScope`].
    pub(crate) fn new(inner: BoxProcessor, scope: JoinScope) -> Self {
        Self { inner, scope }
    }
}

impl Service<Exchange> for JoinScopeBaked {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        // Readiness is reserved on `self.inner`; the clone consumed by the
        // future owns its own handle (the same rule the error adapter in
        // camel-api documents for permit-style layers).
        let mut inner = self.inner.clone();
        let scope = self.scope;
        Box::pin(scope.set(inner.call(exchange)))
    }
}

/// Whether `uri` targets a joined sql step on `datasource`.
///
/// Membership test of the wrap condition, delegated to
/// [`crate::transacted_walk::joins_block`] (ONE predicate for every
/// membership consumer, sql-managed-join task 3.1): scheme `sql:`, the
/// `datasource` parameter naming the block datasource, and
/// `transactionMode=Managed`. An unparseable URI is not a hard `false`:
/// the delegated predicate falls back to the fail-closed literal `&`/`=`
/// scan, so this returns `false` only when `datasource` and
/// `transactionMode=Managed` are not literally present — the send
/// resolution still reports the real error, while a malformed query can
/// never hide a sql step from the wrap guard. Bake-gate membership is
/// deliberately identical to the walk's membership by construction: both
/// consumers call this one predicate.
pub(crate) fn joined_sql_uri(uri: &str, datasource: &str) -> bool {
    crate::transacted_walk::joins_block(uri, datasource)
}

/// Wrap `producer` with the block scope when the effective send URI targets
/// a joined sql step inside the block.
///
/// The single wrap decision shared by every wrap site (`To`, `LayeredTo`,
/// `DivertCopyTo`'s real side, `Enrich`): consulted with the FINAL URI of
/// the send, so intercepted substitutions are judged by where they land.
#[must_use]
pub(crate) fn bake_join_scope(
    ctx: &CompilationContext<'_>,
    uri: &str,
    producer: BoxProcessor,
) -> BoxProcessor {
    match &ctx.transacted_block {
        Some((datasource, scope)) if joined_sql_uri(uri, datasource) => {
            BoxProcessor::new(JoinScopeBaked::new(producer, *scope))
        }
        _ => producer,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use camel_api::transaction::join::{BlockSession, JoinScope};
    use camel_api::transaction::{
        BeginFuture, FinalizeFuture, TransactionOutcome, TransactionSession, TransactionState,
    };
    use camel_api::{
        BoxProcessor, BoxProcessorExt, CamelError, Exchange, Message, ProducerContext,
        StepLifecycle,
    };
    use camel_bean::BeanRegistry;
    use camel_component_api::{
        Component, ComponentContext, Endpoint, RuntimeObservability,
        test_support::NoopRuntimeObservability,
    };
    use tower::ServiceExt;

    use super::*;
    use crate::CacheRegistry;
    use crate::ClaimCheckRegistry;
    use crate::IdempotentRegistry;
    use crate::intercept::{InterceptAction, InterceptRule, InterceptRules};
    use crate::lifecycle::adapters::route_controller::SharedLanguageRegistry;
    use crate::lifecycle::adapters::step_compilers::build_registry;
    use crate::lifecycle::adapters::step_resolution::FunctionStagingMode;
    use crate::lifecycle::application::route_definition::BuilderStep;

    /// Exchange spy doubling as the `sql:` producer: every call records the
    /// [`JoinScope`] it observed, then passes the exchange through.
    #[derive(Clone)]
    struct Spy {
        observed: Arc<Mutex<Vec<Option<u64>>>>,
    }

    impl Spy {
        fn new() -> Self {
            Self {
                observed: Arc::new(Mutex::new(Vec::new())),
            }
        }

        /// The scopes observed so far (raw ids, `None` outside any baked
        /// scope).
        fn observed(&self) -> Vec<Option<u64>> {
            self.observed.lock().expect("spy mutex").clone()
        }

        fn processor(&self) -> BoxProcessor {
            let observed = Arc::clone(&self.observed);
            BoxProcessor::from_fn(move |ex: Exchange| {
                let observed = Arc::clone(&observed);
                Box::pin(async move {
                    observed
                        .lock()
                        .expect("spy mutex")
                        .push(JoinScope::current().map(JoinScope::get));
                    Ok(ex)
                })
            })
        }
    }

    /// Endpoint whose producer IS the spy.
    struct SpyEndpoint {
        uri: String,
        spy: Spy,
    }

    impl Endpoint for SpyEndpoint {
        fn uri(&self) -> &str {
            &self.uri
        }

        fn create_consumer(
            &self,
            _rt: Arc<dyn RuntimeObservability>,
        ) -> Result<Box<dyn camel_component_api::Consumer>, CamelError> {
            Err(CamelError::EndpointCreationFailed("not a consumer".into()))
        }

        fn create_producer(
            &self,
            _rt: Arc<dyn RuntimeObservability>,
            _ctx: &ProducerContext,
        ) -> Result<BoxProcessor, CamelError> {
            Ok(self.spy.processor())
        }

        fn lifecycle(&self) -> Option<Arc<dyn StepLifecycle>> {
            None
        }
    }

    /// Component vending spy endpoints for a scheme.
    struct SpyComponent {
        scheme: &'static str,
        spy: Spy,
    }

    #[async_trait]
    impl Component for SpyComponent {
        fn scheme(&self) -> &str {
            self.scheme
        }

        fn create_endpoint(
            &self,
            uri: &str,
            _ctx: &dyn ComponentContext,
        ) -> Result<Box<dyn Endpoint>, CamelError> {
            Ok(Box::new(SpyEndpoint {
                uri: uri.to_string(),
                spy: self.spy.clone(),
            }))
        }
    }

    /// Scheme → component map implementing [`ComponentContext`] (the
    /// endpoints tests' shared stub).
    struct TestCompilerContext {
        components: HashMap<String, Arc<dyn Component>>,
    }

    impl ComponentContext for TestCompilerContext {
        fn resolve_component(&self, scheme: &str) -> Option<Arc<dyn Component>> {
            self.components.get(scheme).cloned()
        }
        fn resolve_language(&self, _name: &str) -> Option<Arc<dyn camel_language_api::Language>> {
            None
        }
        fn metrics(&self) -> Arc<dyn camel_api::MetricsCollector> {
            Arc::new(camel_api::NoOpMetrics)
        }
        fn platform_service(&self) -> Arc<dyn camel_api::PlatformService> {
            Arc::new(camel_api::NoopPlatformService::default())
        }
        fn register_route_health_check(
            &self,
            _route_id: &str,
            _check: Arc<dyn camel_api::AsyncHealthCheck>,
        ) {
        }
        fn unregister_route_health_check(&self, _route_id: &str) {}
    }

    /// Owned compilation fixture: every context borrows from `self`, so a
    /// test builds one fixture and derives as many contexts as it needs.
    struct Fixture {
        pc: ProducerContext,
        rt: Arc<dyn RuntimeObservability>,
        languages: SharedLanguageRegistry,
        beans: Arc<Mutex<BeanRegistry>>,
        component_ctx: Arc<dyn ComponentContext>,
        staging: FunctionStagingMode,
        idempotent_repositories: IdempotentRegistry,
        claim_check_repositories: ClaimCheckRegistry,
        cache_repositories: CacheRegistry,
    }

    impl Fixture {
        fn new(components: Vec<Arc<dyn Component>>) -> Self {
            let mut map: HashMap<String, Arc<dyn Component>> = HashMap::new();
            for component in components {
                map.insert(component.scheme().to_string(), component);
            }
            Self {
                pc: ProducerContext::default(),
                rt: Arc::new(NoopRuntimeObservability),
                languages: Arc::new(Mutex::new(HashMap::new())),
                beans: Arc::new(Mutex::new(BeanRegistry::new())),
                component_ctx: Arc::new(TestCompilerContext { components: map }),
                staging: FunctionStagingMode::DirectAdd,
                idempotent_repositories: IdempotentRegistry::new(),
                claim_check_repositories: ClaimCheckRegistry::new(),
                cache_repositories: CacheRegistry::new(),
            }
        }

        fn ctx(
            &self,
            transacted_block: Option<(String, JoinScope)>,
            intercept: InterceptRules,
        ) -> CompilationContext<'_> {
            CompilationContext {
                producer_ctx: &self.pc,
                rt: Arc::clone(&self.rt),
                languages: &self.languages,
                beans: &self.beans,
                function_invoker: None,
                component_ctx: Arc::clone(&self.component_ctx),
                route_id: None,
                staging_mode: &self.staging,
                idempotent_repositories: &self.idempotent_repositories,
                claim_check_repositories: &self.claim_check_repositories,
                cache_repositories: &self.cache_repositories,
                transaction_managers: None,
                transacted_block,
                intercept,
            }
        }
    }

    /// Minimal session handle for the tests' [`BlockSession`]: the decorator
    /// never touches the session, so a fixed-state stub suffices.
    struct StubTxSession;

    impl TransactionSession for StubTxSession {
        fn datasource(&self) -> &str {
            "pg"
        }

        fn state(&self) -> TransactionState {
            TransactionState::Active
        }

        fn begin(&self) -> BeginFuture<'_> {
            Box::pin(std::future::ready(Ok(())))
        }

        fn set_rollback_only(&self) {}

        fn is_rollback_only(&self) -> bool {
            false
        }

        fn commit(&self) -> FinalizeFuture<'_> {
            Box::pin(std::future::ready(Ok(TransactionOutcome::Committed)))
        }

        fn rollback(&self) -> FinalizeFuture<'_> {
            Box::pin(std::future::ready(Ok(TransactionOutcome::RolledBack)))
        }
    }

    /// Compile `To(uri)` through the full registry dispatch (the same path
    /// production takes) and return the compiled producer.
    fn compile_to(ctx: &CompilationContext<'_>, uri: &str) -> BoxProcessor {
        let registry = build_registry();
        let compiled = registry
            .compile_step(BuilderStep::To(uri.into()), 0, ctx)
            .expect("To compilation succeeds");
        match compiled {
            Some(super::super::step_compilers::CompiledStep::Process { processor, .. }) => {
                processor
            }
            Some(other) => panic!("expected CompiledStep::Process, got {other:?}"),
            None => panic!("no compiler handled the To step"),
        }
    }

    /// sqltrans-exec 1.3: a joined sql step compiled inside the block
    /// context bakes the block scope AT THE PRODUCER — running inside the
    /// block's `BlockSession`, the spy observes the scope the decorator
    /// installed, not the ambient absence of one.
    #[tokio::test]
    async fn joined_sql_step_bakes_scope_at_producer() {
        let spy = Spy::new();
        let fixture = Fixture::new(vec![Arc::new(SpyComponent {
            scheme: "sql",
            spy: spy.clone(),
        })]);
        let ctx = fixture.ctx(
            Some(("pg".into(), JoinScope::new(5))),
            InterceptRules::default(),
        );
        let processor = compile_to(&ctx, "sql:select 1?datasource=pg&transactionMode=Managed");

        let session = BlockSession::new("pg", JoinScope::new(5), Arc::new(StubTxSession));
        session
            .enter(async {
                ServiceExt::oneshot(processor, Exchange::new(Message::new("x")))
                    .await
                    .expect("joined step call succeeds");
            })
            .await;

        assert_eq!(
            spy.observed(),
            vec![Some(5)],
            "the producer must observe the block's baked scope inside the block session"
        );
    }

    /// The wrapper travels with the producer, not with the route task: a
    /// tower::buffer::Buffer worker runs the wrapper's synchronous call on its
    /// own task but returns the inner response future to the caller, which
    /// polls it. JoinScope::set installs the scope while the future is polled,
    /// so the scope lands on the caller task. The recorded scope proves the
    /// wrapper travelled with the producer across the layer, not that the
    /// worker polled it.
    #[tokio::test]
    async fn joined_sql_step_behind_buffer_layer_still_baked() {
        let spy = Spy::new();
        let fixture = Fixture::new(vec![Arc::new(SpyComponent {
            scheme: "sql",
            spy: spy.clone(),
        })]);
        let ctx = fixture.ctx(
            Some(("pg".into(), JoinScope::new(5))),
            InterceptRules::default(),
        );
        let processor = compile_to(&ctx, "sql:select 1?datasource=pg&transactionMode=Managed");

        // Buffer's worker only runs the synchronous call and hands the response
        // future back; the spy future is polled on the caller task, so the
        // recorded scope proves the wrapper travelled with the producer.
        let buffered = tower::buffer::Buffer::new(processor, 4);

        let session = BlockSession::new("pg", JoinScope::new(5), Arc::new(StubTxSession));
        session
            .enter(async {
                ServiceExt::oneshot(buffered, Exchange::new(Message::new("x")))
                    .await
                    .expect("buffered call succeeds");
            })
            .await;

        assert_eq!(
            spy.observed(),
            vec![Some(5)],
            "the polling task must land inside the baked scope (the wrapper travelled with the producer)"
        );
    }

    /// Regression guard for the task-local contract behind
    /// `tower::buffer::Buffer`: the worker returns the inner response future
    /// to the caller, so the caller's poll holds both the baked JoinScope and
    /// the block session and the joined branch is taken.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn buffered_layer_inside_a_block_joins_the_session() {
        use camel_api::LayerFactory;
        use camel_api::transaction::join::current_block_session;

        /// Records `(baked scope, block-session present)` on the task that
        /// polls the producer.
        type Cells = Arc<Mutex<Vec<(Option<u64>, bool)>>>;

        struct CellsEndpoint {
            uri: String,
            cells: Cells,
        }

        impl Endpoint for CellsEndpoint {
            fn uri(&self) -> &str {
                &self.uri
            }

            fn create_consumer(
                &self,
                _rt: Arc<dyn RuntimeObservability>,
            ) -> Result<Box<dyn camel_component_api::Consumer>, CamelError> {
                Err(CamelError::EndpointCreationFailed("not a consumer".into()))
            }

            fn create_producer(
                &self,
                _rt: Arc<dyn RuntimeObservability>,
                _ctx: &ProducerContext,
            ) -> Result<BoxProcessor, CamelError> {
                let cells = Arc::clone(&self.cells);
                Ok(BoxProcessor::from_fn(move |ex: Exchange| {
                    let cells = Arc::clone(&cells);
                    Box::pin(async move {
                        cells.lock().expect("cells mutex").push((
                            JoinScope::current().map(JoinScope::get),
                            current_block_session().is_some(),
                        ));
                        Ok(ex)
                    })
                }))
            }

            fn lifecycle(&self) -> Option<Arc<dyn StepLifecycle>> {
                None
            }
        }

        struct CellsComponent {
            cells: Cells,
        }

        #[async_trait]
        impl Component for CellsComponent {
            fn scheme(&self) -> &str {
                "sql"
            }

            fn create_endpoint(
                &self,
                uri: &str,
                _ctx: &dyn ComponentContext,
            ) -> Result<Box<dyn Endpoint>, CamelError> {
                Ok(Box::new(CellsEndpoint {
                    uri: uri.to_string(),
                    cells: Arc::clone(&self.cells),
                }))
            }
        }

        struct StubManager;

        impl camel_api::transaction::TransactionManager for StubManager {
            fn datasource(&self) -> &str {
                "pg"
            }

            fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
                panic!("the load walk must never open a session");
            }

            fn acquire_deadline(&self) -> std::time::Duration {
                std::time::Duration::from_secs(1)
            }
        }

        let cells: Cells = Arc::default();
        let fixture = Fixture::new(vec![Arc::new(CellsComponent {
            cells: Arc::clone(&cells),
        })]);
        let ctx = fixture.ctx(
            Some(("pg".into(), JoinScope::new(5))),
            InterceptRules::default(),
        );
        let step = BuilderStep::LayeredTo {
            uri: "sql:select 1?datasource=pg&transactionMode=Managed".into(),
            factory: LayerFactory::new(tower::buffer::BufferLayer::new(4)),
        };

        // (1) LOAD: the shared walk accepts the buffered joined step today.
        crate::transacted_walk::walk_transacted_block(
            &BuilderStep::Transacted {
                datasource: "pg".into(),
                steps: vec![step.clone()],
            },
            &|datasource| {
                (datasource == "pg").then(|| {
                    Arc::new(StubManager) as Arc<dyn camel_api::transaction::TransactionManager>
                })
            },
            &|_datasource| Some("postgres://probe/db".to_string()),
        )
        .expect("today the load walk accepts a buffered joined step");

        // (2) COMPILE: the route compiler accepts it too.
        let compiled = build_registry()
            .compile_step(step, 0, &ctx)
            .expect("the buffered joined step compiles")
            .expect("the LayeredTo compiler handles the step");
        let processor = match compiled {
            super::super::step_compilers::CompiledStep::Process { processor, .. } => processor,
            other => panic!("expected CompiledStep::Process, got {other:?}"),
        };

        // (3) RUN: the polling task keeps the baked scope AND the block
        // session — Buffer's worker hands the inner future back to the caller,
        // so the joined producer takes the join branch, not JoinSessionMissing.
        let session = BlockSession::new("pg", JoinScope::new(5), Arc::new(StubTxSession));
        session
            .enter(async {
                ServiceExt::oneshot(processor, Exchange::new(Message::new("x")))
                    .await
                    .expect("the probe producer itself succeeds");
            })
            .await;

        assert_eq!(
            cells.lock().expect("cells mutex").clone(),
            vec![(Some(5), true)],
            "Buffer returns the inner future to the caller: the polling task keeps both cells"
        );
    }

    /// No block context, no wrap: the same step compiles to the bare spy
    /// producer, which observes no baked scope (the pool path, unchanged).
    #[tokio::test]
    async fn standalone_sql_step_not_wrapped() {
        let spy = Spy::new();
        let fixture = Fixture::new(vec![Arc::new(SpyComponent {
            scheme: "sql",
            spy: spy.clone(),
        })]);
        let ctx = fixture.ctx(None, InterceptRules::default());
        let processor = compile_to(&ctx, "sql:select 1?datasource=pg");

        ServiceExt::oneshot(processor, Exchange::new(Message::new("x")))
            .await
            .expect("standalone step call succeeds");

        assert_eq!(
            spy.observed(),
            vec![None],
            "outside a block the producer must observe no baked scope"
        );
    }

    /// Membership by FINAL URI: a `SkipTo` rule that redirects a send onto
    /// a joined sql URI compiles through `compile_to` with the TARGET, so
    /// the compiled producer carries the baked scope even though the
    /// authored step's scheme is never resolved.
    #[tokio::test]
    async fn intercepted_skip_to_joined_sql_is_wrapped() {
        let spy = Spy::new();
        let fixture = Fixture::new(vec![Arc::new(SpyComponent {
            scheme: "sql",
            spy: spy.clone(),
        })]);

        // The seam constructor skips the mock:-target validation: this test
        // pins the SkipTo-onto-sql substitution itself.
        let intercept = InterceptRules::unvalidated(vec![InterceptRule {
            uri: "test:in".into(),
            action: InterceptAction::SkipTo {
                uri: "sql:insert into t626 (v) values (1)?datasource=pg&transactionMode=Managed"
                    .into(),
            },
        }]);
        let ctx = fixture.ctx(Some(("pg".into(), JoinScope::new(5))), intercept);

        // The ORIGINAL step targets `test:` — only the rule's TARGET
        // resolves, so only the sql scheme needs a component.
        let processor = compile_to(&ctx, "test:in");

        ServiceExt::oneshot(processor, Exchange::new(Message::new("x")))
            .await
            .expect("intercepted send succeeds");

        assert_eq!(
            spy.observed(),
            vec![Some(5)],
            "a SkipTo landing on a joined sql URI must wrap the target producer"
        );
    }

    /// The wrap condition is Managed-keyed (sql-managed-join): only a
    /// `sql:` URI whose params literally carry the block datasource and
    /// `transactionMode=Managed` joins. Unparseable URIs are not a hard
    /// `false` — the delegated predicate falls back to the fail-closed
    /// literal scan, so membership never depends on `parse_uri` succeeding.
    #[test]
    fn joined_sql_uri_matches_scheme_and_datasource() {
        assert!(joined_sql_uri(
            "sql:select 1?datasource=pg&transactionMode=Managed",
            "pg"
        ));
        assert!(
            !joined_sql_uri("sql:select 1?datasource=pg", "pg"),
            "an Auto/untagged endpoint does not join"
        );
        assert!(
            !joined_sql_uri("sql:select 1?datasource=pg&transactionMode=managed", "pg"),
            "the Managed token is case-sensitive"
        );
        assert!(
            !joined_sql_uri(
                "sql:select 1?datasource=audit&transactionMode=Managed",
                "pg"
            ),
            "a foreign datasource is not a joined step"
        );
        assert!(
            !joined_sql_uri("sql:select 1", "pg"),
            "an unnamed datasource is not a joined step"
        );
        assert!(
            !joined_sql_uri("direct:x?datasource=pg&transactionMode=Managed", "pg"),
            "only the sql scheme joins"
        );
        assert!(
            !joined_sql_uri("no-scheme", "pg"),
            "an unparseable URI is not joined unless the params are literally present"
        );
    }
}
