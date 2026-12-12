//! Route-level error-handler binding and dispatch-record tests
//! (builder-error-handler-binding).
//!
//! Pins, on every authoring surface, that a declared route-level error
//! handler binds through the single compile-time binding point
//! (`RouteDefinition.error_handler`):
//!
//! - `builder_dlc` / `canonical_dlc` / `yaml_dlc`: the builder API, the
//!   canonical `RouteDefinition` API and declarative YAML all dispatch a
//!   failing exchange to the configured dead-letter channel;
//! - `log_only_dispatch_record`: a bound `log_only()` handler whose policy
//!   chain produces no delegate reports that truth (ERROR, structured
//!   `error` field) and never claims no handler is configured;
//! - `no_handler_default_record`: a route with no handler keeps the
//!   consumer's own failure record and neither terminal handler message.
//!
//! Log capture follows the `business_error_policy_test.rs` pattern: a
//! fmt-json subscriber installed as a thread-local scoped default around a
//! current-thread-runtime block_on of the whole route run. The process-wide
//! registry default is installed once at binary start so tracing callsite
//! interest is cached as enabled before any sibling test reaches the
//! callsites without a subscriber (rc-img5 / rc-6jarb).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;

use camel_api::BoxProcessor;
use camel_api::CamelError;
use camel_api::Exchange;
use camel_api::OpaqueProcessor;
use camel_api::error_handler::ErrorHandlerConfig;
use camel_builder::RouteBuilder;
use camel_builder::StepAccumulator;
use camel_component_api::test_support::acquire_deadline;
use camel_core::BuilderStep;
use camel_core::RouteDefinition;
use camel_dsl::parse_yaml;
use camel_test::CamelTestContext;
use tower::Service;
use tower::ServiceExt;

/// Pre-fix dispatch text: claims no handler is configured even though the
/// dispatch site is only reachable through a configured handler.
const OLD_TERMINAL_MESSAGE: &str = "Exchange failed with no error handler configured";

/// Post-fix dispatch text: the configured handler has no delegate for this
/// error.
const TRUTHFUL_TERMINAL_MESSAGE: &str =
    "Exchange failed; the configured error handler has no delegate for this error";

/// Install one process-global registry default so the production tracing
/// callsites cache interest as enabled even when a sibling test executes
/// them without a capture subscriber (guard contract in
/// `camel_component_api::test_support::log_capture`).
#[ctor::ctor(unsafe)]
fn install_global_tracing_registry() {
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
}

fn test_rt() -> Arc<dyn camel_component_api::RuntimeObservability> {
    Arc::new(camel_component_api::NoOpComponentContext)
}

fn direct_not_registered(err: &CamelError) -> bool {
    matches!(
        err,
        CamelError::EndpointCreationFailed(msg)
            if msg.starts_with("direct endpoint '") && msg.ends_with("' not registered")
    )
}

async fn build_direct_producer(
    h: &CamelTestContext,
    endpoint_uri: &str,
    context_label: &str,
) -> BoxProcessor {
    let ctx = acquire_deadline(h.ctx(), context_label, Duration::from_secs(10)).await;
    let producer_ctx = ctx.producer_context();
    let registry = ctx.registry();
    let component = registry
        .get("direct")
        .expect("direct component not registered");
    let endpoint = component
        .create_endpoint(endpoint_uri, &*ctx)
        .expect("failed to create direct endpoint");
    endpoint
        .create_producer(test_rt(), &producer_ctx)
        .expect("failed to create direct producer")
}

/// Send to a `direct:` endpoint, retrying while the consumer registration
/// task lags `start()` (no post-start sleep; same helper as do_try_test).
async fn send_when_registered(
    h: &CamelTestContext,
    endpoint_uri: &str,
    exchange: Exchange,
) -> Result<Exchange, CamelError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let attempt = match tokio::time::timeout_at(deadline, async {
            let producer =
                build_direct_producer(h, endpoint_uri, "camel context (send_when_registered)")
                    .await;
            producer.oneshot(exchange.clone()).await
        })
        .await
        {
            Ok(result) => result,
            Err(_elapsed) => {
                return Err(CamelError::ProcessorError(format!(
                    "direct endpoint '{endpoint_uri}': send_when_registered deadline elapsed"
                )));
            }
        };
        match attempt {
            Err(err) if direct_not_registered(&err) && tokio::time::Instant::now() < deadline => {
                tokio::task::yield_now().await;
            }
            other => return other,
        }
    }
}

// ── Log capture ─────────────────────────────────────────────────────────

#[derive(Clone)]
struct JsonLogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for JsonLogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for JsonLogBuffer {
    type Writer = JsonLogBuffer;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Run `f` with a DEBUG-level fmt-json capture subscriber installed on the
/// current thread and return its result plus one parsed record per event.
fn capture_debug_records<T>(f: impl FnOnce() -> T) -> (T, Vec<serde_json::Value>) {
    let buffer = JsonLogBuffer(Arc::new(Mutex::new(Vec::new())));
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(tracing_subscriber::filter::LevelFilter::DEBUG)
        .without_time()
        .with_writer(buffer.clone())
        .finish();

    let output = {
        use tracing_subscriber::util::SubscriberInitExt;
        let _guard = subscriber.set_default();
        f()
    };

    let raw = buffer
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let records = raw
        .split(|&b| b == b'\n')
        .filter(|line| !line.iter().all(|b| b.is_ascii_whitespace()))
        .map(|line| {
            serde_json::from_slice(line).unwrap_or_else(|e| {
                panic!(
                    "captured log line is not JSON ({e}): {}",
                    String::from_utf8_lossy(line)
                )
            })
        })
        .collect();
    (output, records)
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current-thread runtime")
        .block_on(future)
}

/// Structured field lookup: fmt-json nests event fields under `fields`.
fn field_str<'a>(record: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    record.get(name).and_then(|v| v.as_str()).or_else(|| {
        record
            .get("fields")
            .and_then(|f| f.get(name))
            .and_then(|v| v.as_str())
    })
}

fn level_of(record: &serde_json::Value) -> Option<&str> {
    record.get("level").and_then(|l| l.as_str())
}

fn target_of(record: &serde_json::Value) -> &str {
    record
        .get("target")
        .and_then(|t| t.as_str())
        .unwrap_or_default()
}

/// No captured record may carry the pre-fix dispatch text.
fn assert_no_old_terminal_record(records: &[serde_json::Value], test: &str) {
    for record in records {
        assert!(
            !record.to_string().contains(OLD_TERMINAL_MESSAGE),
            "{test}: no record may claim no error handler is configured: {record}"
        );
    }
}

// ── Canonical-surface fixture ───────────────────────────────────────────

/// A `tower::Service` failing with `TypeConversionFailed`, used to author a
/// canonical `RouteDefinition` without the builder.
#[derive(Clone)]
struct FailingStep {
    message: &'static str,
}

impl Service<Exchange> for FailingStep {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _exchange: Exchange) -> Self::Future {
        let message = self.message;
        Box::pin(async move { Err(CamelError::TypeConversionFailed(message.into())) })
    }
}

fn failing_step(message: &'static str) -> BuilderStep {
    let step = BoxProcessor::new(FailingStep { message });
    BuilderStep::Processor(OpaqueProcessor(step))
}

// ── Dead-letter binding on the three authoring surfaces ─────────────────

#[test]
fn builder_dlc() {
    let (_outcome, records) = capture_debug_records(|| {
        block_on(async {
            let h = CamelTestContext::builder()
                .with_direct()
                .with_mock()
                .build()
                .await;
            let route = RouteBuilder::from("direct:ehb-builder-dlc")
                .route_id("ehb-builder-dlc")
                .process(|_ex| async {
                    Err::<Exchange, CamelError>(CamelError::TypeConversionFailed(
                        "builder-dlc".into(),
                    ))
                })
                .error_handler(ErrorHandlerConfig::dead_letter_channel("mock:dlc"))
                .build()
                .expect("builder route with a dead-letter handler must build");
            h.add_route(route)
                .await
                .expect("builder route add must succeed");
            h.start().await;
            let outcome =
                send_when_registered(&h, "direct:ehb-builder-dlc", Exchange::default()).await;

            let dlc = h
                .mock()
                .get_endpoint("dlc")
                .expect("mock:dlc endpoint must exist");
            dlc.await_exchanges(1, Duration::from_secs(5)).await;
            dlc.assert_exchange_count(1).await;
            let received = dlc.get_received_exchanges().await;
            assert!(
                matches!(
                    received[0].error,
                    Some(CamelError::TypeConversionFailed(ref message)) if message == "builder-dlc"
                ),
                "the builder dead-letter exchange must carry the step error, got: {:?}",
                received[0].error
            );

            h.stop().await;
            outcome
        })
    });

    assert_no_old_terminal_record(&records, "builder_dlc");
}

#[test]
fn canonical_dlc() {
    let _outcome = block_on(async {
        let h = CamelTestContext::builder()
            .with_direct()
            .with_mock()
            .build()
            .await;
        let route = RouteDefinition::new(
            "direct:ehb-canonical-dlc",
            vec![failing_step("canonical-dlc")],
        )
        .with_route_id("ehb-canonical-dlc")
        .with_error_handler(ErrorHandlerConfig::dead_letter_channel("mock:dlc"));
        h.add_route(route)
            .await
            .expect("canonical route add must succeed");
        h.start().await;
        let outcome =
            send_when_registered(&h, "direct:ehb-canonical-dlc", Exchange::default()).await;

        let dlc = h
            .mock()
            .get_endpoint("dlc")
            .expect("mock:dlc endpoint must exist");
        dlc.await_exchanges(1, Duration::from_secs(5)).await;
        dlc.assert_exchange_count(1).await;
        let received = dlc.get_received_exchanges().await;
        assert!(
            matches!(
                received[0].error,
                Some(CamelError::TypeConversionFailed(ref message)) if message == "canonical-dlc"
            ),
            "the canonical dead-letter exchange must carry the step error, got: {:?}",
            received[0].error
        );

        h.stop().await;
        outcome
    });
}

#[test]
fn yaml_dlc() {
    let _outcome = block_on(async {
        let h = CamelTestContext::builder()
            .with_direct()
            .with_mock()
            .build()
            .await;
        let yaml = r#"
routes:
  - id: "ehb-yaml-dlc"
    from: "direct:ehb-yaml-dlc"
    error_handler:
      dead_letter_channel: "mock:dlc"
    steps:
      - convert_body_to: "xml"
"#;
        for route in parse_yaml(yaml).expect("YAML parse failed") {
            h.add_route(route)
                .await
                .expect("declarative route add must succeed");
        }
        h.start().await;
        let outcome = send_when_registered(&h, "direct:ehb-yaml-dlc", Exchange::default()).await;

        let dlc = h
            .mock()
            .get_endpoint("dlc")
            .expect("mock:dlc endpoint must exist");
        dlc.await_exchanges(1, Duration::from_secs(5)).await;
        dlc.assert_exchange_count(1).await;
        let received = dlc.get_received_exchanges().await;
        assert!(
            matches!(received[0].error, Some(CamelError::TypeConversionFailed(_))),
            "the declarative dead-letter exchange must carry the step error, got: {:?}",
            received[0].error
        );

        h.stop().await;
        outcome
    });
}

// ── Producer-less dispatch record ───────────────────────────────────────

#[test]
fn log_only_dispatch_record() {
    let (outcome, records) = capture_debug_records(|| {
        block_on(async {
            let h = CamelTestContext::builder().with_direct().build().await;
            let route = RouteBuilder::from("direct:ehb-log-only")
                .route_id("ehb-log-only")
                .process(|_ex| async {
                    Err::<Exchange, CamelError>(CamelError::TypeConversionFailed(
                        "log-only-dispatch".into(),
                    ))
                })
                .error_handler(
                    ErrorHandlerConfig::log_only()
                        .on_exception(|e| matches!(e, CamelError::TypeConversionFailed(_)))
                        .build(),
                )
                .build()
                .expect("builder route with a log-only handler must build");
            h.add_route(route)
                .await
                .expect("builder route add must succeed");
            h.start().await;
            let outcome =
                send_when_registered(&h, "direct:ehb-log-only", Exchange::default()).await;
            h.stop().await;
            outcome
        })
    });

    assert_no_old_terminal_record(&records, "log_only_dispatch_record");

    let dispatch_records: Vec<&serde_json::Value> = records
        .iter()
        .filter(|record| {
            target_of(record) == "camel_processor::error_handler"
                && level_of(record) == Some("ERROR")
                && field_str(record, "message") == Some(TRUTHFUL_TERMINAL_MESSAGE)
        })
        .collect();
    assert_eq!(
        dispatch_records.len(),
        1,
        "exactly one truthful producer-less dispatch record must be emitted, got: {records:?}"
    );
    let error_field = field_str(dispatch_records[0], "error").unwrap_or_else(|| {
        panic!(
            "the dispatch record must carry the structured error field: {}",
            dispatch_records[0]
        )
    });
    assert!(
        error_field.contains("TypeConversionFailed(\"log-only-dispatch\")"),
        "the dispatch record must identify the injected failure, got: {error_field}"
    );

    assert!(
        matches!(
            outcome,
            Err(CamelError::TypeConversionFailed(ref message)) if message == "log-only-dispatch"
        ),
        "the configured handler must not absorb the error, got: {outcome:?}"
    );
}

#[test]
fn no_handler_default_record() {
    let (outcome, records) = capture_debug_records(|| {
        block_on(async {
            let h = CamelTestContext::builder().with_direct().build().await;
            let route = RouteBuilder::from("direct:ehb-no-handler")
                .route_id("ehb-no-handler")
                .process(|_ex| async {
                    Err::<Exchange, CamelError>(CamelError::TypeConversionFailed(
                        "no-handler-default".into(),
                    ))
                })
                .build()
                .expect("builder route without a handler must build");
            h.add_route(route)
                .await
                .expect("builder route add must succeed");
            h.start().await;
            let outcome =
                send_when_registered(&h, "direct:ehb-no-handler", Exchange::default()).await;
            h.stop().await;
            outcome
        })
    });

    assert!(
        matches!(
            outcome,
            Err(CamelError::TypeConversionFailed(ref message)) if message == "no-handler-default"
        ),
        "a route without a handler must propagate the original error, got: {outcome:?}"
    );

    let consumer_records: Vec<&serde_json::Value> = records
        .iter()
        .filter(|record| {
            target_of(record) == "camel_component_direct"
                && level_of(record) == Some("ERROR")
                && field_str(record, "message") == Some("direct consumer pipeline error")
        })
        .collect();
    assert!(
        !consumer_records.is_empty(),
        "the direct consumer must keep its own failure record, got: {records:?}"
    );

    assert_no_old_terminal_record(&records, "no_handler_default_record");

    for record in &records {
        assert!(
            !record.to_string().contains(TRUTHFUL_TERMINAL_MESSAGE),
            "a route without a handler must not emit the configured-handler dispatch text: {record}"
        );
    }
}
