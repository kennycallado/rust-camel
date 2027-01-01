//! Integration test: a non-stream bean invocation whose guest awaits a host
//! producer future that never resolves is bounded by the absolute invocation
//! deadline and fails with the structured timeout error; the engine stays
//! usable for a subsequent invocation.
//!
//! Drives the prebuilt `camel-call-bean-guest.wasm` fixture: `invoke("call")`
//! reads the target URI from `input.body`, calls the `camel_call` host
//! function, and writes the producer reply back into `input.body`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use camel_api::{
    Body, BoxProcessor, CamelError, ComponentMetricsLevers, Exchange, Message, MetricsCollector,
    PlatformService, ProducerContext,
};
use camel_bean::BeanProcessor;
use camel_component_api::{
    Component, ComponentContext, Endpoint, NoOpComponentContext, RuntimeObservability,
};
use camel_component_wasm::WasmConfig;
use camel_component_wasm::bean::WasmBean;
use camel_language_api::Language;

/// Path to the prebuilt bean-world camel-call fixture (methods: ["call"]).
fn bean_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/camel-call-bean-guest.wasm")
}

/// Producer behavior for the test schemes.
#[derive(Clone, Copy)]
enum ProducerBehavior {
    /// Never resolves: models a host future suspended forever.
    Stall,
    /// Sets `output` to a fixed `"ok-reply"` text body.
    Reply,
}

/// Minimal `ComponentContext` resolving the `stall` and `ok` schemes.
struct StallOkCtx {
    inner: NoOpComponentContext,
}

impl ComponentContext for StallOkCtx {
    fn resolve_component(&self, scheme: &str) -> Option<Arc<dyn Component>> {
        match scheme {
            "stall" => Some(Arc::new(TestComponent {
                scheme: "stall",
                behavior: ProducerBehavior::Stall,
            })),
            "ok" => Some(Arc::new(TestComponent {
                scheme: "ok",
                behavior: ProducerBehavior::Reply,
            })),
            _ => None,
        }
    }

    fn resolve_language(&self, name: &str) -> Option<Arc<dyn Language>> {
        self.inner.resolve_language(name)
    }

    fn metrics(&self) -> Arc<dyn MetricsCollector> {
        ComponentContext::metrics(&self.inner)
    }

    fn component_metric_levers(&self) -> ComponentMetricsLevers {
        self.inner.component_metric_levers()
    }

    fn platform_service(&self) -> Arc<dyn PlatformService> {
        self.inner.platform_service()
    }

    fn register_route_health_check(
        &self,
        route_id: &str,
        check: Arc<dyn camel_api::AsyncHealthCheck>,
    ) {
        self.inner.register_route_health_check(route_id, check);
    }

    fn unregister_route_health_check(&self, route_id: &str) {
        self.inner.unregister_route_health_check(route_id);
    }
}

struct TestComponent {
    scheme: &'static str,
    behavior: ProducerBehavior,
}

impl Component for TestComponent {
    fn scheme(&self) -> &str {
        self.scheme
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(TestEndpoint {
            uri: uri.to_string(),
            behavior: self.behavior,
        }))
    }
}

struct TestEndpoint {
    uri: String,
    behavior: ProducerBehavior,
}

impl Endpoint for TestEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn camel_component_api::Consumer>, CamelError> {
        Err(CamelError::EndpointCreationFailed(
            "test endpoint exposes no consumer".into(),
        ))
    }

    fn create_producer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Ok(tower::util::BoxCloneSyncService::new(TestProducer {
            behavior: self.behavior,
        }))
    }

    fn polling_consumer(&self) -> Option<Box<dyn camel_component_api::PollingConsumer>> {
        None
    }
}

#[derive(Clone)]
struct TestProducer {
    behavior: ProducerBehavior,
}

impl tower::Service<Exchange> for TestProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn std::future::Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        match self.behavior {
            ProducerBehavior::Stall => {
                Box::pin(std::future::pending::<Result<Exchange, CamelError>>())
            }
            ProducerBehavior::Reply => Box::pin(async move {
                exchange.output = Some(Message::new(Body::Text("ok-reply".into())));
                Ok(exchange)
            }),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn bean_invoke_deadline_drops_pending_host_call() {
    let ctx: Arc<dyn ComponentContext> = Arc::new(StallOkCtx {
        inner: NoOpComponentContext,
    });
    let config = WasmConfig {
        allow_call_schemes: "stall,ok".to_string(),
        timeout_secs: 1,
        ..WasmConfig::default()
    };
    let bean = WasmBean::new(bean_fixture(), config, ctx, HashMap::new())
        .await
        .expect("bean fixture loads");

    // Independent paused-time guard: a missing deadline fails red here
    // instead of hanging the suite.
    let mut exchange = Exchange::new(Message::new(Body::Text("stall:probe".into())));
    let first = tokio::time::timeout(Duration::from_secs(5), bean.call("call", &mut exchange))
        .await
        .expect("bean call must be bounded by the deadline, not hang");
    assert!(
        matches!(&first, Err(CamelError::ProcessorError(msg)) if msg.contains("timed out after 1s")),
        "expected ProcessorError naming the 1s deadline, got {first:?}"
    );

    // The engine remains usable after the dropped invocation.
    let mut exchange = Exchange::new(Message::new(Body::Text("ok:probe".into())));
    bean.call("call", &mut exchange)
        .await
        .expect("second bean call must succeed after a dropped invocation");
    assert_eq!(
        exchange.input.body,
        Body::Text("ok-reply".into()),
        "guest must replace input.body with the producer reply"
    );
}
