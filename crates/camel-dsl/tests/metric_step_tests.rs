//! `metric` step: load validation and runtime emission (dsl-metric-step).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use camel_api::{CamelError, Exchange, Message, MetricStepError, MetricsCollector};
use camel_component_api::NoOpComponentContext;
use camel_component_direct::DirectComponent;
use camel_core::CamelContext;
use serde_json::json;
use tower::ServiceExt;

/// One recorded counter or histogram call: `(name, value, labels)`.
type Recorded = (String, f64, Vec<(String, String)>);

/// Test double that records counter and histogram calls; every other
/// `MetricsCollector` method is a no-op.
#[derive(Default)]
struct RecordingMetrics {
    counters: Mutex<Vec<Recorded>>,
    histograms: Mutex<Vec<Recorded>>,
}

impl RecordingMetrics {
    fn new() -> Self {
        Self::default()
    }

    fn record(store: &Mutex<Vec<Recorded>>, name: &str, value: f64, labels: &[(&str, &str)]) {
        store
            .lock()
            .expect("recording metrics lock is not poisoned")
            .push((
                name.to_string(),
                value,
                labels
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect(),
            ));
    }

    fn counters(&self) -> Vec<Recorded> {
        self.counters
            .lock()
            .expect("recording metrics lock is not poisoned")
            .clone()
    }

    fn histograms(&self) -> Vec<Recorded> {
        self.histograms
            .lock()
            .expect("recording metrics lock is not poisoned")
            .clone()
    }
}

impl MetricsCollector for RecordingMetrics {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}
    fn increment_errors(&self, _route_id: &str, _error_type: &str) {}
    fn increment_exchanges(&self, _route_id: &str) {}
    fn set_queue_depth(&self, _queue: &str, _depth: usize) {}
    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}

    fn record_histogram(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        Self::record(&self.histograms, name, value, labels);
    }

    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        Self::record(&self.counters, name, value, labels);
    }
}

fn plain_exchange() -> Exchange {
    Exchange::new(Message::new("payload"))
}

/// Build a context wired to `collector`, load `yaml`, start it, and send one
/// exchange through `direct:start`.
async fn run_route(
    yaml: &str,
    exchange: Exchange,
    collector: Arc<RecordingMetrics>,
) -> Result<Exchange, CamelError> {
    let mut ctx = CamelContext::builder()
        .metrics(collector)
        .build()
        .await
        .expect("test context builds");
    ctx.register_component(DirectComponent::new());

    let definitions = camel_dsl::parse_yaml(yaml).expect("route loads and compiles");
    for definition in definitions {
        ctx.add_route_definition(definition)
            .await
            .expect("route definition adds");
    }
    ctx.start().await.expect("context starts");

    let producer_ctx = ctx.producer_context();
    let component = ctx
        .registry()
        .get("direct")
        .expect("direct component is registered");
    let endpoint = component
        .create_endpoint("direct:start", &ctx)
        .expect("direct endpoint resolves");
    let producer = endpoint
        .create_producer(Arc::new(NoOpComponentContext), &producer_ctx)
        .expect("direct producer builds");
    producer.oneshot(exchange).await
}

#[tokio::test]
async fn metric_step_inc_declares_a_counter() {
    let yaml = r#"
routes:
  - id: metric-inc
    from: direct:start
    steps:
      - metric:
          inc:
            name: orders_total
            labels:
              outcome: success
"#;

    let collector = Arc::new(RecordingMetrics::new());
    run_route(yaml, plain_exchange(), Arc::clone(&collector))
        .await
        .expect("metric route processes the exchange");

    assert_eq!(
        collector.counters(),
        vec![(
            "orders_total".to_string(),
            1.0,
            vec![("outcome".to_string(), "success".to_string())]
        )],
        "exactly one counter record for the declared instrument"
    );
    assert!(
        collector.histograms().is_empty(),
        "a counter-only step records no histogram"
    );
}

#[tokio::test]
async fn metric_step_record_declares_a_histogram() {
    let yaml = r#"
routes:
  - id: metric-record
    from: direct:start
    steps:
      - metric:
          record:
            name: order_value_usd
            value:
              header: order.value
              max: 1000
"#;

    let mut message = Message::new("payload");
    message.set_header("order.value", json!(12.5));

    let collector = Arc::new(RecordingMetrics::new());
    run_route(yaml, Exchange::new(message), Arc::clone(&collector))
        .await
        .expect("metric route processes the exchange");

    assert_eq!(
        collector.histograms(),
        vec![("order_value_usd".to_string(), 12.5, Vec::new())],
        "exactly one histogram record for the declared instrument"
    );
    assert!(
        collector.counters().is_empty(),
        "a record-only step records no counter"
    );
}

#[test]
fn label_expression_resolving_to_an_undeclared_value_fails_at_load() {
    let yaml = r#"
routes:
  - id: metric-open-label
    from: direct:start
    steps:
      - metric:
          inc:
            name: orders_total
            labels:
              channel:
                simple: "${header.channel}"
"#;

    let err = match camel_dsl::parse_yaml(yaml) {
        Ok(_) => panic!("open label must fail load"),
        Err(err) => err,
    };
    let message = err.to_string();
    match err {
        CamelError::UserMetric(MetricStepError::LabelNotClosed {
            instrument, label, ..
        }) => {
            assert_eq!(instrument, "orders_total");
            assert_eq!(label, "channel");
        }
        other => panic!("expected LabelNotClosed, got {other:?}"),
    }
    assert!(
        message.contains("orders_total"),
        "error must name the instrument: {message}"
    );
    assert!(
        message.contains("channel"),
        "error must name the label: {message}"
    );
}

#[test]
fn yaml_route_with_buckets_loads() {
    let yaml = r#"
routes:
  - id: bucket-ok
    from: direct:start
    steps:
      - metric:
          record:
            name: order_value_usd
            buckets: [0.5, 5, 50, 500, 5000]
            value:
              header: order.value
              max: 1000
"#;

    let definitions = camel_dsl::parse_yaml(yaml).expect("declared buckets must load");
    assert_eq!(
        definitions.len(),
        1,
        "the bucket route compiles to exactly one definition"
    );
}

#[test]
fn yaml_route_with_unsorted_buckets_fails_load() {
    let yaml = r#"
routes:
  - id: bucket-unsorted
    from: direct:start
    steps:
      - metric:
          record:
            name: order_value_usd
            buckets: [5, 1]
            value:
              header: order.value
              max: 1000
"#;

    let err = match camel_dsl::parse_yaml(yaml) {
        Ok(_) => panic!("an unsorted bucket list must fail load"),
        Err(err) => err,
    };
    let message = err.to_string();
    match err {
        CamelError::UserMetric(MetricStepError::BucketsNotIncreasing { instrument, index }) => {
            assert_eq!(instrument, "order_value_usd");
            assert_eq!(index, 1, "the second declared boundary breaks the order");
        }
        other => panic!("expected BucketsNotIncreasing, got {other:?}"),
    }
    assert!(
        message.contains("order_value_usd"),
        "error must name the instrument: {message}"
    );
}
