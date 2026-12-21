//! Integration test: the bean-path `camel_call` host function reaches the
//! registry's observability handle, proving the `RegistryObservability`
//! adapter serves both the INIT store and `create_store` (bd rc-igvrl).
//!
//! Drives the `camel-call-bean-guest.wasm` fixture: on `init` with an
//! `"init-uri"` config pair it calls `camel-call`; on `invoke("call", ..)`
//! it reads the target URI from `input.body` and calls it. The fake
//! producer emits the component-operation/error families through the
//! threaded `RuntimeObservability` handle, and the recording collector
//! asserts they arrived.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use camel_api::BoxProcessor;
use camel_api::{
    Body, CamelError, ComponentMetricsLevers, Exchange, Message, MetricsCollector, PlatformService,
    ProducerContext,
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

/// Config granting the `fake` call scheme; the default denies every scheme.
fn bean_config() -> WasmConfig {
    WasmConfig {
        allow_call_schemes: "fake".to_string(),
        ..WasmConfig::default()
    }
}

/// `MetricsCollector` capturing both emission families.
#[derive(Default)]
struct RecordingCollector {
    errors: Mutex<Vec<(String, String)>>,
    ops: Mutex<Vec<(String, String, String)>>,
}

impl RecordingCollector {
    fn errors(&self) -> Vec<(String, String)> {
        self.errors.lock().expect("errors lock").clone()
    }

    fn ops(&self) -> Vec<(String, String, String)> {
        self.ops.lock().expect("ops lock").clone()
    }
}

impl MetricsCollector for RecordingCollector {
    fn record_exchange_duration(&self, _: &str, _: Duration) {}
    fn increment_errors(&self, component: &str, error_type: &str) {
        self.errors
            .lock()
            .expect("errors lock")
            .push((component.to_string(), error_type.to_string()));
    }
    fn increment_exchanges(&self, _: &str) {}
    fn set_queue_depth(&self, _: &str, _: usize) {}
    fn record_circuit_breaker_change(&self, _: &str, _: &str, _: &str) {}
    fn record_component_operation(&self, component: &str, operation: &str, outcome: &str) {
        self.ops.lock().expect("ops lock").push((
            component.to_string(),
            operation.to_string(),
            outcome.to_string(),
        ));
    }
}

/// `ComponentContext` with a recording collector and levers enabling only
/// the `fake` component, resolving `fake` to [`FakeCallComponent`].
struct RecordingCtx {
    inner: NoOpComponentContext,
    collector: Arc<RecordingCollector>,
}

impl ComponentContext for RecordingCtx {
    fn resolve_component(&self, scheme: &str) -> Option<Arc<dyn Component>> {
        if scheme == "fake" {
            Some(Arc::new(FakeCallComponent))
        } else {
            None
        }
    }

    fn resolve_language(&self, name: &str) -> Option<Arc<dyn Language>> {
        self.inner.resolve_language(name)
    }

    fn metrics(&self) -> Arc<dyn MetricsCollector> {
        Arc::clone(&self.collector) as Arc<dyn MetricsCollector>
    }

    fn component_metric_levers(&self) -> ComponentMetricsLevers {
        ComponentMetricsLevers::new(true, false, BTreeMap::from([("fake".to_string(), true)]))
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

fn recording_ctx() -> (Arc<RecordingCtx>, Arc<RecordingCollector>) {
    let collector = Arc::new(RecordingCollector::default());
    let ctx = Arc::new(RecordingCtx {
        inner: NoOpComponentContext,
        collector: Arc::clone(&collector),
    });
    (ctx, collector)
}

struct FakeCallComponent;

impl Component for FakeCallComponent {
    fn scheme(&self) -> &str {
        "fake"
    }

    fn create_endpoint(
        &self,
        uri: &str,
        _ctx: &dyn ComponentContext,
    ) -> Result<Box<dyn Endpoint>, CamelError> {
        Ok(Box::new(FakeCallEndpoint {
            uri: uri.to_string(),
        }))
    }
}

struct FakeCallEndpoint {
    uri: String,
}

impl Endpoint for FakeCallEndpoint {
    fn uri(&self) -> &str {
        &self.uri
    }

    fn create_consumer(
        &self,
        _rt: Arc<dyn RuntimeObservability>,
    ) -> Result<Box<dyn camel_component_api::Consumer>, CamelError> {
        Err(CamelError::EndpointCreationFailed(
            "fake endpoint exposes no consumer".into(),
        ))
    }

    fn create_producer(
        &self,
        rt: Arc<dyn RuntimeObservability>,
        _ctx: &ProducerContext,
    ) -> Result<BoxProcessor, CamelError> {
        Ok(tower::util::BoxCloneSyncService::new(FakeProducer {
            rt,
            uri: self.uri.clone(),
        }))
    }

    fn polling_consumer(&self) -> Option<Box<dyn camel_component_api::PollingConsumer>> {
        None
    }
}

/// Fake producer: emits the failure op + error family when the URI contains
/// `fail`, otherwise the success op and a fixed reply body.
#[derive(Clone)]
struct FakeProducer {
    rt: Arc<dyn RuntimeObservability>,
    uri: String,
}

impl tower::Service<Exchange> for FakeProducer {
    type Response = Exchange;
    type Error = CamelError;
    type Future =
        std::pin::Pin<Box<dyn std::future::Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut exchange: Exchange) -> Self::Future {
        let rt = Arc::clone(&self.rt);
        let fail = self.uri.contains("fail");
        Box::pin(async move {
            if fail {
                rt.component_metrics("fake").observe("call", true);
                return Err(CamelError::ProcessorError(
                    "fake:fail producer rejected the probe".into(),
                ));
            }
            rt.component_metrics("fake").observe("call", false);
            exchange.output = Some(Message::new(Body::Text("fake-call-reply".into())));
            Ok(exchange)
        })
    }
}

// ---------------------------------------------------------------------------
// Test 1: success invoke path records the component operation
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bean_camel_call_success_emits_component_operation() {
    let (ctx, collector) = recording_ctx();
    let bean = WasmBean::new(bean_fixture(), bean_config(), ctx, HashMap::new())
        .await
        .expect("bean fixture loads");

    let mut exchange = Exchange::new(Message::new(Body::Text("fake:ok".into())));
    bean.call("call", &mut exchange)
        .await
        .expect("bean call must succeed");

    assert_eq!(
        exchange.input.body,
        Body::Text("fake-call-reply".into()),
        "guest must replace input.body with the producer reply"
    );
    assert_eq!(
        collector.ops(),
        vec![(
            "fake".to_string(),
            "call".to_string(),
            "success".to_string()
        )],
        "success must emit exactly one component operation; NoOp would record nothing"
    );
    assert!(
        collector.errors().is_empty(),
        "success must not emit any error family"
    );
}

// ---------------------------------------------------------------------------
// Test 2: producer failure emits the failure outcome and error family
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bean_camel_call_producer_failure_emits_error_family() {
    let (ctx, collector) = recording_ctx();
    let bean = WasmBean::new(bean_fixture(), bean_config(), ctx, HashMap::new())
        .await
        .expect("bean fixture loads");

    let mut exchange = Exchange::new(Message::new(Body::Text("fake:fail".into())));
    let err = bean
        .call("call", &mut exchange)
        .await
        .expect_err("fake:fail producer must fail the bean call");

    assert!(
        err.to_string().contains("fake:fail"),
        "error must carry the failing URI, got: {err}"
    );
    let ops = collector.ops();
    assert_eq!(
        ops.iter()
            .filter(|(c, o, outcome)| c == "fake" && o == "call" && outcome == "failure")
            .count(),
        1,
        "failure outcome must be recorded exactly once, got: {ops:?}"
    );
    assert_eq!(
        collector.errors(),
        vec![("fake".to_string(), "e:fake:call".to_string())],
        "failure must increment exactly one error-family entry"
    );
}

// ---------------------------------------------------------------------------
// Test 3: init path reaches the init store's observability handle
// ---------------------------------------------------------------------------

#[tokio::test]
async fn bean_init_path_camel_call_reaches_init_store_handle() {
    let (ctx, collector) = recording_ctx();
    let bean_config_map = HashMap::from([("init-uri".to_string(), "fake:ok".to_string())]);
    let _bean = WasmBean::new(bean_fixture(), bean_config(), ctx, bean_config_map)
        .await
        .expect("bean init camel_call must succeed");

    assert_eq!(
        collector.ops(),
        vec![(
            "fake".to_string(),
            "call".to_string(),
            "success".to_string()
        )],
        "the init store must serve the registry observability handle"
    );
    assert!(
        collector.errors().is_empty(),
        "successful init must not emit any error family"
    );
}
