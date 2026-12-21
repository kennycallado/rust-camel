//! End-to-end metrics wiring tests (metrics-handle-late-binding T1.4).
//!
//! Exercises the one shared late-bound metrics handle through the three
//! service modes a context can be in:
//!
//! 1. **prom-only** — `[observability.prometheus]` enabled: one exchange
//!    through a failing route must surface BOTH the pipeline families
//!    (`camel_exchanges_total`, from the tracer adapter's per-exchange
//!    recording) AND the component error family (`camel_errors_total`,
//!    from the direct consumer's b-prime increment) in the scraped body.
//!    This is the rc-685y end-to-end: before the effective-tracer-config
//!    fix, prom-only mode left the pipeline disabled and the scrape showed
//!    no exchange families at all.
//! 2. **otel stand-in** — `[observability.otel]` enabled (which forces the
//!    tracer pipeline on) but no real exporter: a `RecordingLifecycle`
//!    registered post-build mirrors how the real OtelService registers
//!    (inside `configure_context`, after the context is built).
//! 3. **both-registered composition** — prometheus via `configure_context`
//!    plus the recording lifecycle after it: registration composes, so both
//!    collectors observe the same exchange.
//! 4. **late registration** — no observability at all: routes added first,
//!    then the recording lifecycle registered on the BUILT context. With
//!    the pipeline disabled, the observable emission is the component path
//!    (the direct consumer's error increment through the runtime handle).
//! 5. **cache-EIP dynamic families** — prom-only mode, a YAML route with a
//!    `cache:` step on the default `memory` repository, hit and miss driven
//!    by header value, and the scrape asserting the collector's single-prefix
//!    exposition families `camel_cache_hits` / `camel_cache_misses` (rc-kah44
//!    evidence).
//!
//! Harness idioms mirror `otel_direct_hop_regression.rs` (route building,
//! direct-producer drive with startup-race retries, startup-wait polling)
//! and `camel-function/tests/protocol.rs` (poll-GET against a locally
//! bound server). The prometheus port is staged with a bound
//! `tokio::net::TcpListener` parked in the service's staged-listener map
//! because the service is constructed inside `configure_context`, leaving
//! the ephemeral port undiscoverable otherwise. The error leg uses the default
//! `failIfNoConsumers=true`: the readiness-phase failure inside the traced
//! step is recorded by the tracer adapter's `poll_ready` Err arm (rc-mn8n)
//! — same families, same labels as the call-time path (see
//! `add_failing_route`).

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_api::{
    CamelError, Exchange, Lifecycle, Message, MetricsCollector, RuntimeCommand, Value,
};
use camel_builder::{RouteBuilder, StepAccumulator};
use camel_component_api::{NoOpComponentContext, RuntimeObservability};
use camel_component_direct::DirectComponent;
use camel_config::config::CamelConfig;
use camel_core::CamelContext;
use tower::ServiceExt;

// ---------------------------------------------------------------------------
// Recording collector + lifecycle stand-in
// ---------------------------------------------------------------------------

/// Collects every `MetricsCollector` observation as `method:key` strings.
/// Histogram keys render as `name|k=v,k=v` so the label set of a family
/// is assertable (steplatency 3.1 asserts the `step_duration_secs`
/// contract labels this way).
struct RecordingCollector {
    calls: Arc<Mutex<Vec<String>>>,
}

impl RecordingCollector {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Arc::new(Mutex::new(Vec::new())),
        })
    }

    fn push(&self, method: &str, key: &str) {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(format!("{method}:{key}"));
    }

    fn snapshot(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl MetricsCollector for RecordingCollector {
    fn record_exchange_duration(&self, route_id: &str, _duration: Duration) {
        self.push("record_exchange_duration", route_id);
    }

    fn increment_errors(&self, route_id: &str, _error_type: &str) {
        self.push("increment_errors", route_id);
    }

    fn increment_exchanges(&self, route_id: &str) {
        self.push("increment_exchanges", route_id);
    }

    fn set_queue_depth(&self, route_id: &str, _depth: usize) {
        self.push("set_queue_depth", route_id);
    }

    fn record_circuit_breaker_change(&self, route_id: &str, _from: &str, _to: &str) {
        self.push("record_circuit_breaker_change", route_id);
    }

    fn record_histogram(&self, name: &str, _value: f64, labels: &[(&str, &str)]) {
        let rendered = labels
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(",");
        self.push("record_histogram", &format!("{name}|{rendered}"));
    }

    fn record_counter(&self, name: &str, _value: f64, _labels: &[(&str, &str)]) {
        self.push("record_counter", name);
    }
}

/// Mirrors how `PrometheusService`/`OtelService` expose their collector:
/// a `Lifecycle` whose `as_metrics_collector` returns the recording one.
struct RecordingLifecycle {
    collector: Arc<RecordingCollector>,
}

#[async_trait]
impl Lifecycle for RecordingLifecycle {
    fn name(&self) -> &str {
        "recording-metrics-stand-in"
    }

    async fn start(&mut self) -> Result<(), CamelError> {
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), CamelError> {
        Ok(())
    }

    fn as_metrics_collector(&self) -> Option<Arc<dyn MetricsCollector>> {
        Some(Arc::clone(&self.collector) as Arc<dyn MetricsCollector>)
    }
}

// ---------------------------------------------------------------------------
// Harness helpers
// ---------------------------------------------------------------------------

fn test_rt() -> Arc<dyn RuntimeObservability> {
    Arc::new(NoOpComponentContext)
}

async fn context_from_toml(toml: &str) -> CamelContext {
    let config: CamelConfig = toml::from_str(toml).expect("test TOML parses into CamelConfig");
    let mut ctx = CamelConfig::configure_context(&config)
        .await
        .expect("configure_context succeeds");
    // configure_context registers no components by default; the direct
    // component backs both the route entry and the error leg.
    ctx.register_component(DirectComponent::new());
    ctx
}

/// `direct:entry → to:direct:missing` — the proven error path, driven on
/// the readiness path (default `failIfNoConsumers=true`):
/// `DirectProducer::poll_ready` fails fast ("direct endpoint 'missing' not
/// registered") BEFORE the traced step call. Since rc-mn8n the tracer
/// adapter's `poll_ready` Err arm records the same duration/exchanges/
/// errors families with the same labels as the call-time Err arm, so the
/// pipeline path is observable without opting out of the readiness check,
/// and the direct consumer still reports the b-prime increment on the
/// failed `send_and_wait`.
async fn add_failing_route(ctx: &CamelContext) {
    let route = RouteBuilder::from("direct:entry")
        .route_id("entry")
        .to("direct:missing")
        .build()
        .expect("failing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("failing route registers");
}

/// A passing route (`direct:ok`): one successful exchange through it gives
/// the tests a CALL-TIME attempt, so the duration family — call-time only
/// per the ADR-0066 population contract — has an observation even when the
/// failing leg fails on the readiness path (which records exchanges and
/// errors but never duration).
async fn add_working_route(ctx: &CamelContext) {
    let route = RouteBuilder::from("direct:ok")
        .route_id("ok")
        .process(|ex| async move { Ok(ex) })
        .build()
        .expect("working route builds");
    ctx.add_route_definition(route)
        .await
        .expect("working route registers");
}

/// Drive one successful exchange through `direct:ok`.
async fn run_one_working_exchange(ctx: &CamelContext) {
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(ctx, "direct:ok", Duration::from_secs(1)),
    )
    .await
    .expect("exchange through working route completes within 5s");
    assert!(
        outcome.is_ok(),
        "direct:ok must complete the exchange, got {outcome:?}"
    );
}

async fn route_started(ctx: &CamelContext, route_id: &str) -> bool {
    matches!(
        ctx.runtime_route_status(route_id).await,
        Ok(Some(status)) if status == "Started"
    )
}

async fn wait_for_started(ctx: &CamelContext, route_ids: &[&str]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let mut all_started = true;
        for id in route_ids {
            if !tokio::time::timeout(Duration::from_secs(5), route_started(ctx, id))
                .await
                .expect("route status poll stalled in wait_for_started")
            {
                all_started = false;
                break;
            }
        }
        if all_started {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "routes {route_ids:?} did not reach Started within 5s"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Drive one InOut exchange through `direct:entry` via a direct producer
/// (fresh producer per attempt, retried on fast errors so startup
/// registration races cannot masquerade as route failures).
async fn drive_exchange(
    ctx: &CamelContext,
    retry_window: Duration,
) -> Result<Exchange, CamelError> {
    drive_exchange_to(ctx, "direct:entry", retry_window).await
}

/// Drive one InOut exchange through the given `direct:<name>` entry via a
/// fresh direct producer. `retry_window` of `Duration::ZERO` means
/// SINGLE-SHOT: the first Err returns immediately, so exactly-once
/// assertions count real dispatch invocations, not retry artifacts
/// (the default failing-exchange driver retries every Err for a second,
/// which would yield dozens of b′ emissions and make exactly-once
/// unassertable).
async fn drive_exchange_to(
    ctx: &CamelContext,
    endpoint: &str,
    retry_window: Duration,
) -> Result<Exchange, CamelError> {
    let deadline = tokio::time::Instant::now() + retry_window;
    loop {
        let producer = {
            let producer_ctx = ctx.producer_context();
            let registry = ctx.registry();
            let component = registry
                .get("direct")
                .expect("direct component not registered");
            let endpoint = component
                .create_endpoint(endpoint, ctx)
                .expect("failed to create direct endpoint");
            endpoint
                .create_producer(test_rt(), &producer_ctx)
                .expect("failed to create direct producer")
        };
        match producer
            .oneshot(Exchange::new_in_out(Message::new("metrics-probe")))
            .await
        {
            Ok(reply) => return Ok(reply),
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Run one exchange through the failing route and assert it failed.
async fn run_one_failing_exchange(ctx: &CamelContext) {
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange(ctx, Duration::from_secs(1)),
    )
    .await
    .expect("exchange through failing route completes within 5s");
    assert!(
        outcome.is_err(),
        "to:direct:missing must fail the exchange (target has no consumer)"
    );
}

/// Poll until the recording collector observed a call for every prefix.
async fn wait_for_calls(collector: &RecordingCollector, prefixes: &[&str]) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let calls = collector.snapshot();
        if prefixes
            .iter()
            .all(|p| calls.iter().any(|c| c.starts_with(p)))
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "recording collector never observed {prefixes:?}; got {calls:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Poll `GET /metrics` until the exchange-disposition family has an
/// observed sample — a non-empty body alone can precede our first exchange
/// (process-level families render immediately), and a HELP/TYPE header can
/// precede any observation, so the poll waits for the `{` of a labeled
/// sample line: evidence the exchange actually landed.
async fn poll_metrics_body(port: u16) -> String {
    let url = format!("http://127.0.0.1:{port}/metrics");
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(resp) = client.get(&url).send().await
            && resp.status().is_success()
            && let Ok(body) = resp.text().await
            && body.contains("camel_exchanges_total{")
        {
            return body;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "prometheus /metrics never exposed a camel_exchanges_total sample at {url}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prometheus_only_emits_pipeline_and_component_metrics() {
    let port = support::stage_prometheus_listener("127.0.0.1").await;
    let toml_cfg = format!(
        r#"[observability.prometheus]
enabled = true
host = "127.0.0.1"
port = {port}
"#
    );

    let mut ctx = context_from_toml(&toml_cfg).await;
    add_failing_route(&ctx).await;
    add_working_route(&ctx).await;
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry", "ok"]).await;

    // The failed leg records exchanges+errors on the readiness path
    // (duration stays call-time only); the working leg provides the
    // call-time duration observation.
    run_one_failing_exchange(&ctx).await;
    run_one_working_exchange(&ctx).await;

    let body = poll_metrics_body(port).await;
    assert!(
        body.contains("camel_exchanges_total{"),
        "pipeline exchange-disposition family must have a sample in /metrics:\n{body}"
    );
    assert!(
        body.contains("camel_exchange_duration_seconds"),
        "pipeline duration family missing from /metrics:\n{body}"
    );
    assert!(
        body.contains("camel_errors_total{"),
        "error family must have a sample in /metrics:\n{body}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn otel_stand_in_emits_pipeline_and_component_metrics() {
    // Otel enabled forces the tracer pipeline on (effective_tracer_config);
    // camel-test builds camel-config without its `otel` feature, so no real
    // OtelService exists — the RecordingLifecycle registered post-build is
    // the faithful mirror of the real service's registration point.
    let toml_cfg = r#"[observability.otel]
enabled = true
"#;

    let mut ctx = context_from_toml(toml_cfg).await;
    let collector = RecordingCollector::new();
    ctx = ctx.with_lifecycle(RecordingLifecycle {
        collector: Arc::clone(&collector),
    });
    add_failing_route(&ctx).await;
    add_working_route(&ctx).await;
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry", "ok"]).await;

    // The failed leg records exchanges+errors on the readiness path; the
    // working leg provides the call-time duration observation.
    run_one_failing_exchange(&ctx).await;
    run_one_working_exchange(&ctx).await;

    wait_for_calls(
        &collector,
        &[
            "increment_exchanges:",
            "record_exchange_duration:",
            "increment_errors:",
        ],
    )
    .await;

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_registered_composes() {
    let port = support::stage_prometheus_listener("127.0.0.1").await;
    let toml_cfg = format!(
        r#"[observability.prometheus]
enabled = true
host = "127.0.0.1"
port = {port}
"#
    );

    // configure_context registers PrometheusService first; the recording
    // lifecycle goes in after it — registration composes, never replaces.
    let mut ctx = context_from_toml(&toml_cfg).await;
    let collector = RecordingCollector::new();
    ctx = ctx.with_lifecycle(RecordingLifecycle {
        collector: Arc::clone(&collector),
    });
    add_failing_route(&ctx).await;
    add_working_route(&ctx).await;
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry", "ok"]).await;

    // The failed leg records exchanges+errors on the readiness path; the
    // working leg provides the call-time duration observation.
    run_one_failing_exchange(&ctx).await;
    run_one_working_exchange(&ctx).await;

    // Composition is order-agnostic (the handle composes whichever
    // registration arrives second); this test deliberately registers the
    // recording stand-in AFTER prometheus — the reverse of the spec
    // scenario's otel-first wording — to prove the same property from the
    // other side.
    wait_for_calls(
        &collector,
        &[
            "increment_exchanges:",
            "record_exchange_duration:",
            "increment_errors:",
        ],
    )
    .await;
    let body = poll_metrics_body(port).await;
    assert!(
        !body.is_empty()
            && body.contains("camel_exchanges_total")
            && body.contains("camel_exchange_duration_seconds")
            && body.contains("camel_errors_total"),
        "prometheus collector stopped observing after the second registration:\n{body}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_registration_after_routes_observed() {
    // No observability at all: routes go in first, the recording lifecycle
    // is registered on the BUILT context afterwards. This leg stays on the
    // CALL-TIME failure path (`failIfNoConsumers=false`): with the pipeline
    // disabled there is no traced readiness recording (rc-mn8n fixes the
    // TRACED readiness path only), and the test-driven `direct:entry`
    // producer carries the harness's NoOp runtime — so the observable
    // emission is the compiled `direct:missing` producer's call-time lookup
    // failure through its controller-threaded handle.
    let mut ctx = context_from_toml("").await;
    let route = RouteBuilder::from("direct:entry")
        .route_id("entry")
        .to("direct:missing?failIfNoConsumers=false")
        .build()
        .expect("failing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("failing route registers");
    let collector = RecordingCollector::new();
    ctx = ctx.with_lifecycle(RecordingLifecycle {
        collector: Arc::clone(&collector),
    });
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry"]).await;

    run_one_failing_exchange(&ctx).await;

    // The pipeline is disabled here, so the observable emission is the
    // component path: the direct consumer's error increment through the
    // runtime handle the context threaded into the controller.
    wait_for_calls(&collector, &["increment_errors:"]).await;

    ctx.stop().await.expect("context stops");
}

// ---------------------------------------------------------------------------
// b′ failure-signal contract for direct dispatches (direct-inline-fixes
// Fix B, rc-y5nn): every unhandled direct-dispatch failure emits
// `increment_errors` exactly once per failing dispatch invocation through
// the producer's context-threaded handle. Unhandled covers the initial
// registry lookup failure, admission failure, in-pipeline errors, and the
// dispatch timeout; `ConsumerStopping` surrenders emit nothing. All
// exactly-once cases drive SINGLE-SHOT (`Duration::ZERO` retry window)
// after `wait_for_started` so retries cannot multiply emissions.
// ---------------------------------------------------------------------------

/// The recording lifecycle is registered BEFORE `start()` compiles routes,
/// so the producer's controller-threaded `self.runtime.metrics()` reaches
/// the collector even though the producing route's pipeline tracing is
/// unwired (no observability config → tracer pipeline stays off).
async fn unwired_context_with_collector(toml: &str) -> (CamelContext, Arc<RecordingCollector>) {
    let mut ctx = context_from_toml(toml).await;
    let collector = RecordingCollector::new();
    ctx = ctx.with_lifecycle(RecordingLifecycle {
        collector: Arc::clone(&collector),
    });
    (ctx, collector)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_lookup_failure_emits_b_prime_once() {
    let (mut ctx, collector) = unwired_context_with_collector("").await;
    let route = RouteBuilder::from("direct:entry2")
        .route_id("entry2")
        .to("direct:missing2?failIfNoConsumers=false")
        .build()
        .expect("producing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("producing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry2"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry2", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    assert!(
        outcome.is_err(),
        "dispatch to direct:missing2 must fail at registry lookup"
    );

    // The no-entry failure emits through the endpoint-derived attribution
    // `direct:missing2` — distinguishing the component signal from the
    // producing route's traced wrapper.
    let calls = collector.snapshot();
    let component = calls
        .iter()
        .filter(|c| **c == "increment_errors:direct:missing2")
        .count();
    assert_eq!(
        component, 1,
        "lookup failure must emit exactly one component b′ signal; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_pipeline_error_emits_b_prime_once() {
    let (mut ctx, collector) = unwired_context_with_collector("").await;
    let boom = RouteBuilder::from("direct:boom")
        .route_id("boom")
        .process(|_| async {
            Err::<Exchange, CamelError>(CamelError::ProcessorError("bench boom".into()))
        })
        .build()
        .expect("failing consumer route builds");
    ctx.add_route_definition(boom)
        .await
        .expect("failing consumer route registers");
    let entry = RouteBuilder::from("direct:entry3")
        .route_id("entry3")
        .to("direct:boom")
        .build()
        .expect("producing route builds");
    ctx.add_route_definition(entry)
        .await
        .expect("producing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["boom", "entry3"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry3", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    assert!(
        matches!(outcome, Err(CamelError::ProcessorError(_))),
        "dispatch to direct:boom must surface the unhandled pipeline error"
    );

    // Entry-present failures attribute to the consumer entry's route id.
    let calls = collector.snapshot();
    let component = calls
        .iter()
        .filter(|c| **c == "increment_errors:boom")
        .count();
    assert_eq!(
        component, 1,
        "in-pipeline error must emit exactly one b′ signal; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_timeout_error_emits_b_prime_once() {
    let (mut ctx, collector) = unwired_context_with_collector("").await;
    let slow = RouteBuilder::from("direct:slow")
        .route_id("slow")
        .process(|ex| async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(ex)
        })
        .build()
        .expect("slow consumer route builds");
    ctx.add_route_definition(slow)
        .await
        .expect("slow consumer route registers");
    // timeout_ms is the snake_case URI param DirectConfig::from_uri reads;
    // the single timed section (lookup + admission + execution) expires at
    // 1ms while the consumer pipeline sleeps for 50ms.
    let entry = RouteBuilder::from("direct:entry4")
        .route_id("entry4")
        .to("direct:slow?timeout_ms=1")
        .build()
        .expect("producing route builds");
    ctx.add_route_definition(entry)
        .await
        .expect("producing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["slow", "entry4"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry4", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    assert!(
        outcome
            .as_ref()
            .err()
            .is_some_and(|e| e.to_string().contains("timed out")),
        "dispatch to direct:slow must fail with the dispatch timeout, got {outcome:?}"
    );

    // The timeout branch (outer timeout wrapper — tokio drops the inner
    // future, so the inner emission site never ran) emits through the same
    // handle with the endpoint-derived attribution.
    let calls = collector.snapshot();
    let component = calls
        .iter()
        .filter(|c| **c == "increment_errors:direct:slow")
        .count();
    assert_eq!(
        component, 1,
        "timeout failure must emit exactly one b′ signal; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_consumer_stopping_no_emit() {
    let (mut ctx, collector) = unwired_context_with_collector("").await;
    // Stop-race shape (mirrors camel-core inline_dispatcher_tests.rs
    // `inline_consumer_stop_yields_consumer_stopping`): an inline dispatch
    // parks inside the target consumer's pipeline, the target route stops
    // mid-flight, and the dispatch fails with the ConsumerStopping
    // surrender. The drain grace (~5s) elapses before the pipeline token
    // cancels, so the surrender surfaces only after the stop's grace.
    let entered = Arc::new(tokio::sync::Notify::new());
    let probe = Arc::clone(&entered);
    let target = RouteBuilder::from("direct:target5")
        .route_id("target5")
        .process(move |ex| {
            let entered = Arc::clone(&probe);
            async move {
                entered.notify_one();
                std::future::pending::<()>().await;
                Ok(ex)
            }
        })
        .build()
        .expect("parking consumer route builds");
    ctx.add_route_definition(target)
        .await
        .expect("parking consumer route registers");
    let entry = RouteBuilder::from("direct:entry5")
        .route_id("entry5")
        .to("direct:target5")
        .build()
        .expect("producing route builds");
    ctx.add_route_definition(entry)
        .await
        .expect("producing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["target5", "entry5"]).await;

    let runtime = ctx.runtime();
    let stopper = async move {
        entered.notified().await;
        runtime
            .execute(RuntimeCommand::StopRoute {
                route_id: "target5".to_string(),
                command_id: "test:stop:target5".to_string(),
                causation_id: None,
                stop_budget: None,
            })
            .await
            .expect("stopping target5 succeeds");
    };
    let drive = drive_exchange_to(&ctx, "direct:entry5", Duration::ZERO);
    let (outcome, _) = tokio::join!(drive, stopper);
    let err = outcome.expect_err("parked dispatch must fail when the consumer stops");
    assert!(
        matches!(err, CamelError::ConsumerStopping),
        "expected the consumer-stop surrender, got {err:?}"
    );

    // The surrender is not an operator-visible failure: zero b′ emissions
    // are attributable to it. The emission (had it fired) would precede
    // the error surfacing, so the snapshot is final here.
    let calls = collector.snapshot();
    assert!(
        calls.iter().all(|c| !c.starts_with("increment_errors:")),
        "ConsumerStopping surrender must not emit b′; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_wired_route_no_double_count() {
    // Producing route WITH pipeline tracing wired (otel enabled forces the
    // tracer pipeline on; the recording lifecycle registered post-build
    // mirrors the real OtelService registration point).
    let (mut ctx, collector) =
        unwired_context_with_collector("[observability.otel]\nenabled = true\n").await;
    let route = RouteBuilder::from("direct:entry6")
        .route_id("entry6")
        .to("direct:missing3?failIfNoConsumers=false")
        .build()
        .expect("wired producing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("wired producing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry6"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry6", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    assert!(
        outcome.is_err(),
        "dispatch to direct:missing3 must fail at registry lookup"
    );

    // The component b′ signal is counted by its endpoint-derived
    // attribution — exactly once. The traced wrapper's own pipeline-error
    // recording (attributed to the producing route) is separate, additive
    // telemetry: it neither suppresses nor duplicates the component signal.
    let calls = collector.snapshot();
    let component = calls
        .iter()
        .filter(|c| **c == "increment_errors:direct:missing3")
        .count();
    assert_eq!(
        component, 1,
        "wired route must record the component b′ signal exactly once; got {calls:?}"
    );
    assert!(
        calls.iter().any(|c| c.starts_with("increment_errors:")
            && c.as_str() != "increment_errors:direct:missing3"),
        "the traced wrapper's own recording must be present as additive telemetry; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

// ---------------------------------------------------------------------------
// Readiness-failure count contract (rc-mn8n review): one failed exchange on
// a route must increment `camel_exchanges_total` for that route label
// EXACTLY once — the tracer adapter's `poll_ready` Err arm is the only
// recording site that fires for a readiness-phase failure, so both the
// handler path (RouteChannelService; the pipeline gate poll must not add a
// second increment before the invoke re-poll) and the non-handler path
// (Err propagates, call never runs) count one.
// ---------------------------------------------------------------------------

/// Count `method:route` observations for an exact route label.
fn count_calls(calls: &[String], method: &str, route_id: &str) -> usize {
    calls
        .iter()
        .filter(|c| c.as_str() == format!("{method}:{route_id}"))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handler_route_readiness_failure_records_exchange_once() {
    let (mut ctx, collector) =
        unwired_context_with_collector("[observability.otel]\nenabled = true\n").await;
    let route = RouteBuilder::from("direct:entry7")
        .route_id("entry7")
        .error_handler(ErrorHandlerConfig::log_only())
        .to("direct:missing4")
        .build()
        .expect("handler failing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("handler failing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry7"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry7", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    // The readiness failure may be absorbed by the log-only handler; the
    // count contract below holds regardless of the final disposition.
    let _ = outcome;

    let calls = collector.snapshot();
    let exchanges = count_calls(&calls, "increment_exchanges", "entry7");
    assert_eq!(
        exchanges, 1,
        "one failed exchange must record camel_exchanges_total for entry7 exactly once; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_handler_route_readiness_failure_records_exchange_once() {
    let (mut ctx, collector) =
        unwired_context_with_collector("[observability.otel]\nenabled = true\n").await;
    // No error handler configured → the readiness Err propagates out of the
    // gate poll, the call never runs, and the readiness Err arm is the sole
    // recording site.
    let route = RouteBuilder::from("direct:entry8")
        .route_id("entry8")
        .to("direct:missing5")
        .build()
        .expect("non-handler failing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("non-handler failing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry8"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry8", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    assert!(
        outcome.is_err(),
        "readiness failure must propagate without a handler, got {outcome:?}"
    );

    let calls = collector.snapshot();
    let exchanges = count_calls(&calls, "increment_exchanges", "entry8");
    assert_eq!(
        exchanges, 1,
        "one failed exchange must record camel_exchanges_total for entry8 exactly once; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prom_only_handler_route_readiness_failure_records_exchange_once() {
    // Prom-only leg with tracer spans explicitly disabled: this is the one
    // reachable gating that compiles the route to a plain SequentialPipeline
    // over metrics-emitting step wrappers (plain prom-only implies spans via
    // `effective_tracer_config`, which selects the already-guarded
    // TracedPipeline). The handler count contract must hold there too — one
    // readiness failure on the route records `camel_exchanges_total` for the
    // route exactly once.
    let (mut ctx, collector) = unwired_context_with_collector(
        "[observability.prometheus]\nenabled = true\n[observability.tracer]\nenabled = false\n",
    )
    .await;
    let route = RouteBuilder::from("direct:entry9")
        .route_id("entry9")
        .error_handler(ErrorHandlerConfig::log_only())
        .to("direct:missing6")
        .build()
        .expect("prom-only handler failing route builds");
    ctx.add_route_definition(route)
        .await
        .expect("prom-only handler failing route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["entry9"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:entry9", Duration::ZERO),
    )
    .await
    .expect("single-shot exchange completes within 5s");
    // The readiness failure may be absorbed by the log-only handler; the
    // count contract below holds regardless of the final disposition.
    let _ = outcome;

    let calls = collector.snapshot();
    let exchanges = count_calls(&calls, "increment_exchanges", "entry9");
    assert_eq!(
        exchanges, 1,
        "one failed exchange must record camel_exchanges_total for entry9 exactly once; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

// ---------------------------------------------------------------------------
// steplatency 3.1 (ADR-0074): the per-To `step_duration_secs` family through
// the wired OTEL stand-in path. camel-test builds camel-config without its
// `otel` feature, so the recording lifecycle remains the faithful stand-in
// for the real OtelService, and "exported" means the collector the traced
// pipeline records into observed the family. A route holding a `To` step
// must expose `step_duration_secs` labeled with the route id and the
// DECLARED to_uri; a processor-only route must expose no data points for
// the family at all.
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn otel_metrics_expose_step_duration_family() {
    let (mut ctx, collector) =
        unwired_context_with_collector("[observability.otel]\nenabled = true\n").await;
    let entry = RouteBuilder::from("direct:step-entry")
        .route_id("step-entry")
        .to("direct:orders")
        .build()
        .expect("To route builds");
    ctx.add_route_definition(entry)
        .await
        .expect("To route registers");
    let orders = RouteBuilder::from("direct:orders")
        .route_id("orders")
        .process(|ex| async move { Ok(ex) })
        .build()
        .expect("orders consumer route builds");
    ctx.add_route_definition(orders)
        .await
        .expect("orders consumer route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["step-entry", "orders"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:step-entry", Duration::from_secs(1)),
    )
    .await
    .expect("exchange through the To route completes within 5s");
    assert!(
        outcome.is_ok(),
        "the direct:orders consumer must complete the exchange, got {outcome:?}"
    );

    // The traced To step on `step-entry` records the family with the
    // contract label set: the route id of the route holding the step plus
    // the declared (operator-authored) URI, never a resolved target.
    wait_for_calls(
        &collector,
        &["record_histogram:step_duration_secs|route=step-entry"],
    )
    .await;
    let calls = collector.snapshot();
    let sample = calls
        .iter()
        .find(|c| c.starts_with("record_histogram:step_duration_secs|"))
        .expect("step_duration_secs family exported for the To route");
    assert!(
        sample.contains("to_uri=direct:orders"),
        "step_duration_secs sample must carry the declared to_uri label; got {sample}"
    );

    ctx.stop().await.expect("context stops");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn otel_metrics_omit_step_duration_for_processor_route() {
    let (mut ctx, collector) =
        unwired_context_with_collector("[observability.otel]\nenabled = true\n").await;
    let solo = RouteBuilder::from("direct:solo")
        .route_id("solo")
        .process(|ex| async move { Ok(ex) })
        .build()
        .expect("processor-only route builds");
    ctx.add_route_definition(solo)
        .await
        .expect("processor-only route registers");
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["solo"]).await;

    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        drive_exchange_to(&ctx, "direct:solo", Duration::from_secs(1)),
    )
    .await
    .expect("exchange through the processor-only route completes within 5s");
    assert!(
        outcome.is_ok(),
        "the direct:solo route must complete the exchange, got {outcome:?}"
    );

    // Positive control: the traced pipeline DID record the call-time
    // attempt for this route, so the negative assertion below observes a
    // genuinely wired pipeline and not a dead one.
    wait_for_calls(&collector, &["record_exchange_duration:solo"]).await;

    // To-only contract: processor steps carry no declared URI, so the
    // family must have zero data points anywhere in the export.
    let calls = collector.snapshot();
    assert!(
        calls
            .iter()
            .all(|c| !c.starts_with("record_histogram:step_duration_secs")),
        "processor-only route must emit no step_duration_secs data points; got {calls:?}"
    );

    ctx.stop().await.expect("context stops");
}

// ---------------------------------------------------------------------------
// cache-EIP scrape evidence (rc-kah44)
// ---------------------------------------------------------------------------

/// Drive one InOut exchange through `direct:cache-entry` via a fresh direct
/// producer, single-shot: exactly one `oneshot` dispatch, no retry loop.
async fn drive_cache_exchange(ctx: &CamelContext, key: &str) -> Result<Exchange, CamelError> {
    let producer = {
        let producer_ctx = ctx.producer_context();
        let registry = ctx.registry();
        let component = registry
            .get("direct")
            .expect("direct component not registered");
        let endpoint = component
            .create_endpoint("direct:cache-entry", ctx)
            .expect("failed to create direct endpoint");
        endpoint
            .create_producer(test_rt(), &producer_ctx)
            .expect("failed to create direct producer")
    };
    let mut exchange = Exchange::new_in_out(Message::new("cache-scrape-probe"));
    exchange
        .input
        .set_header("cacheKey", Value::String(key.into()));
    producer.oneshot(exchange).await
}

/// Return the sample value of the first exposition line starting with the
/// exact `family{repository="repo"}` prefix (never a substring search over
/// the whole body, which could match a doubled-prefix name). The value is the
/// text after the last space of that line; `None` when no line matches.
fn scrape_sample_value<'a>(body: &'a str, family: &str, repo: &str) -> Option<&'a str> {
    let prefix = format!("{family}{{repository=\"{repo}\"}}");
    let line = body.lines().find(|line| line.starts_with(&prefix))?;
    line.rsplit(' ').next()
}

/// Poll `GET /metrics` until both cache-EIP family samples for the default
/// `memory` repository are exposed. A cache-only route compiles to a single
/// segment step, which records no `camel_exchanges_total` sample, so this
/// waits on the cache families themselves.
async fn poll_cache_scrape_body(port: u16) -> String {
    let url = format!("http://127.0.0.1:{port}/metrics");
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(resp) = client.get(&url).send().await
            && resp.status().is_success()
            && let Ok(body) = resp.text().await
            && body
                .lines()
                .any(|l| l.starts_with("camel_cache_hits{repository=\"memory\"}"))
            && body
                .lines()
                .any(|l| l.starts_with("camel_cache_misses{repository=\"memory\"}"))
        {
            return body;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "prometheus /metrics never exposed the camel_cache_hits/camel_cache_misses families for repository=\"memory\" at {url}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prometheus_scrape_exposes_cache_eip_hit_miss_families() {
    let port = support::stage_prometheus_listener("127.0.0.1").await;
    let toml_cfg = format!(
        r#"[observability.prometheus]
enabled = true
host = "127.0.0.1"
port = {port}
"#
    );

    let mut ctx = context_from_toml(&toml_cfg).await;
    let yaml = r#"
routes:
  - id: "cache-scrape"
    from: "direct:cache-entry"
    steps:
      - cache:
          key: "${header.cacheKey}"
          on_miss:
            - set_body: "fresh"
"#;
    for route in camel_dsl::parse_yaml(yaml).expect("cache YAML parses") {
        ctx.add_route_definition(route)
            .await
            .expect("cache route registers");
    }
    ctx.start().await.expect("context starts");
    wait_for_started(&ctx, &["cache-scrape"]).await;

    // Warm-up: MISS populates the key, on_miss sets "fresh".
    let warm_up = tokio::time::timeout(Duration::from_secs(5), drive_cache_exchange(&ctx, "k"))
        .await
        .expect("warm-up cache exchange completes within 5s");
    assert!(
        warm_up.is_ok(),
        "warm-up cache exchange must succeed, got {warm_up:?}"
    );
    // HIT on the same key.
    let hit = tokio::time::timeout(Duration::from_secs(5), drive_cache_exchange(&ctx, "k"))
        .await
        .expect("hit cache exchange completes within 5s");
    assert!(hit.is_ok(), "cache hit exchange must succeed, got {hit:?}");
    // MISS on an absent key.
    let miss = tokio::time::timeout(Duration::from_secs(5), drive_cache_exchange(&ctx, "absent"))
        .await
        .expect("miss cache exchange completes within 5s");
    assert!(
        miss.is_ok(),
        "cache miss exchange must succeed, got {miss:?}"
    );

    let body = poll_cache_scrape_body(port).await;

    let hits_value = scrape_sample_value(&body, "camel_cache_hits", "memory")
        .expect("camel_cache_hits{repository=\"memory\"} sample must be in /metrics");
    let hits = hits_value
        .parse::<f64>()
        .expect("camel_cache_hits sample value must parse as f64");
    assert_eq!(
        hits, 1.0,
        "exactly one cache hit must be exposed; got {hits_value} in:\n{body}"
    );

    let misses_value = scrape_sample_value(&body, "camel_cache_misses", "memory")
        .expect("camel_cache_misses{repository=\"memory\"} sample must be in /metrics");
    let misses = misses_value
        .parse::<f64>()
        .expect("camel_cache_misses sample value must parse as f64");
    assert_eq!(
        misses, 2.0,
        "warm-up miss plus absent-key miss must expose exactly two misses; got {misses_value} in:\n{body}"
    );

    assert!(
        !body.contains("camel.cache."),
        "the dotted instrument form must not leak into the exposition:\n{body}"
    );

    ctx.stop().await.expect("context stops");
}
