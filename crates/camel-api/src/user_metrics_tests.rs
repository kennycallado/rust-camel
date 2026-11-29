//! Unit tests for the `metric` step grammar and its load-time validation.
//!
//! Wired via `#[cfg(test)] #[path = "user_metrics_tests.rs"] mod tests;` at the
//! bottom of `user_metrics.rs`.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tower::{Service, ServiceExt};

use super::{
    CounterSpec, HistogramSpec, HistogramValueSpec, LabelExpr, MetricInstrument, MetricProcessor,
    MetricStepError, MetricStepSpec, OpenLabel, ProjectedLabel,
};
use crate::error::CamelError;
use crate::exchange::Exchange;
use crate::message::Message;
use crate::metrics::MetricsCollector;
use crate::value::Value;

/// A counter spec with a valid name and one literal label per key.
fn counter_with_labels(labels: impl IntoIterator<Item = (&'static str, LabelExpr)>) -> CounterSpec {
    CounterSpec {
        name: "orders_total".to_string(),
        by: 1,
        labels: labels
            .into_iter()
            .map(|(key, expression)| (key.to_string(), expression))
            .collect(),
    }
}

/// A metric step carrying only `counter`.
fn step_with_counter(counter: CounterSpec) -> MetricStepSpec {
    MetricStepSpec {
        inc: Some(counter),
        record: None,
    }
}

/// A metric step carrying only `histogram`.
fn step_with_histogram(histogram: HistogramSpec) -> MetricStepSpec {
    MetricStepSpec {
        inc: None,
        record: Some(histogram),
    }
}

/// A histogram spec with the given bound and value header.
fn histogram_with(header: &str, max: f64) -> HistogramSpec {
    HistogramSpec {
        name: "order_value_usd".to_string(),
        buckets: None,
        value: HistogramValueSpec {
            header: header.to_string(),
            max,
        },
        labels: BTreeMap::new(),
    }
}

/// A metric step carrying only a histogram with the given `buckets`.
fn histogram_step(buckets: Option<Vec<f64>>) -> MetricStepSpec {
    MetricStepSpec {
        inc: None,
        record: Some(HistogramSpec {
            name: "order_value_usd".to_string(),
            buckets,
            value: HistogramValueSpec {
                header: "value".to_string(),
                max: 1000.0,
            },
            labels: BTreeMap::new(),
        }),
    }
}

#[test]
fn grammar_deserializes_counter_and_histogram() {
    let spec: MetricStepSpec = serde_json::from_value(json!({
        "inc": {"name": "a_total", "labels": {"outcome": "ok"}},
        "record": {"name": "b_ms", "value": {"header": "h", "max": 10}}
    }))
    .expect("grammar example deserializes");

    let counter = spec.inc.as_ref().expect("counter present");
    assert_eq!(counter.name, "a_total");
    assert_eq!(counter.by, 1, "omitted `by` defaults to one");
    assert_eq!(
        counter.labels.get("outcome"),
        Some(&LabelExpr::Literal("ok".to_string()))
    );

    let histogram = spec.record.as_ref().expect("histogram present");
    assert_eq!(histogram.name, "b_ms");
    assert_eq!(histogram.value.header, "h");
    assert_eq!(histogram.value.max, 10.0);

    assert!(
        MetricInstrument::from_spec(spec).is_ok(),
        "the documented grammar example must validate"
    );
}

#[test]
fn open_label_expression_is_named_load_error() {
    let spec = step_with_counter(counter_with_labels([(
        "channel",
        LabelExpr::Open(OpenLabel {
            simple: "${header.x}".to_string(),
        }),
    )]));

    let err = MetricInstrument::from_spec(spec).expect_err("open expression must be rejected");
    match &err {
        MetricStepError::LabelNotClosed {
            instrument,
            label,
            expression,
        } => {
            assert_eq!(instrument, "orders_total");
            assert_eq!(label, "channel");
            assert_eq!(expression, "${header.x}");
        }
        other => panic!("expected LabelNotClosed, got {other:?}"),
    }

    let message = err.to_string();
    assert!(message.contains("orders_total"), "message: {message}");
    assert!(message.contains("channel"), "message: {message}");
}

#[test]
fn empty_step_is_instrument_missing() {
    let spec = MetricStepSpec {
        inc: None,
        record: None,
    };

    match MetricInstrument::from_spec(spec) {
        Err(MetricStepError::InstrumentMissing) => {}
        other => panic!("expected InstrumentMissing, got {other:?}"),
    }
}

#[test]
fn invalid_name_and_reserved_label_keys_are_named() {
    for name in ["1bad", "has-dash"] {
        let spec = step_with_counter(CounterSpec {
            name: name.to_string(),
            by: 1,
            labels: BTreeMap::new(),
        });
        match MetricInstrument::from_spec(spec) {
            Err(MetricStepError::InvalidName { name: rejected }) => {
                assert_eq!(rejected, name);
            }
            other => panic!("expected InvalidName for {name}, got {other:?}"),
        }
    }

    for key in ["le", "quantile", "__x", "bad key"] {
        let spec = step_with_counter(counter_with_labels([(
            key,
            LabelExpr::Literal("v".to_string()),
        )]));
        match MetricInstrument::from_spec(spec) {
            Err(MetricStepError::InvalidLabelKey { instrument, label }) => {
                assert_eq!(instrument, "orders_total");
                assert_eq!(label, key);
            }
            other => panic!("expected InvalidLabelKey for {key}, got {other:?}"),
        }
    }
}

#[test]
fn projection_source_and_values_are_validated() {
    let projection = |header: Option<&str>, property: Option<&str>, values: &[&str]| {
        LabelExpr::Projected(ProjectedLabel {
            header: header.map(str::to_string),
            property: property.map(str::to_string),
            values: values.iter().map(|value| value.to_string()).collect(),
        })
    };
    let error_for = |expression: LabelExpr| {
        MetricInstrument::from_spec(step_with_counter(counter_with_labels([(
            "channel", expression,
        )])))
        .expect_err("projection must be rejected")
    };

    for expression in [
        projection(None, None, &["a"]),
        projection(Some("h"), Some("p"), &["a"]),
    ] {
        assert!(
            matches!(
                error_for(expression),
                MetricStepError::AmbiguousSource { .. }
            ),
            "zero or two sources must be AmbiguousSource"
        );
    }

    assert!(matches!(
        error_for(projection(Some("h"), None, &[])),
        MetricStepError::EmptyValueSet { .. }
    ));

    for (values, duplicate) in [(&["a", "a"][..], "a"), (&["a", "other"][..], "other")] {
        match error_for(projection(Some("h"), None, values)) {
            MetricStepError::DuplicateValue { value, .. } => assert_eq!(value, duplicate),
            other => panic!("expected DuplicateValue for {values:?}, got {other:?}"),
        }
    }

    assert!(matches!(
        error_for(projection(Some("h"), None, &[""])),
        MetricStepError::EmptyValue { .. }
    ));

    // The valid shape builds an instrument.
    assert!(
        MetricInstrument::from_spec(step_with_counter(counter_with_labels([(
            "channel",
            projection(Some("h"), None, &["a", "b"]),
        )])))
        .is_ok()
    );
}

#[test]
fn histogram_bound_is_validated() {
    for max in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        match MetricInstrument::from_spec(step_with_histogram(histogram_with("h", max))) {
            Err(MetricStepError::InvalidMax { instrument }) => {
                assert_eq!(instrument, "order_value_usd");
            }
            other => panic!("expected InvalidMax for {max}, got {other:?}"),
        }
    }

    match MetricInstrument::from_spec(step_with_histogram(histogram_with("   ", 10.0))) {
        Err(MetricStepError::InvalidValueHeader { instrument }) => {
            assert_eq!(instrument, "order_value_usd");
        }
        other => panic!("expected InvalidValueHeader, got {other:?}"),
    }

    assert!(
        MetricInstrument::from_spec(step_with_histogram(histogram_with("order.value", 10.0)))
            .is_ok()
    );
}

#[test]
fn bucket_list_must_be_strictly_increasing() {
    for (buckets, expected_index) in [(vec![1.0, 5.0, 5.0], 2), (vec![5.0, 1.0], 1)] {
        match MetricInstrument::from_spec(histogram_step(Some(buckets))) {
            Err(MetricStepError::BucketsNotIncreasing { instrument, index }) => {
                assert_eq!(instrument, "order_value_usd");
                assert_eq!(index, expected_index);
            }
            other => panic!("expected BucketsNotIncreasing, got {other:?}"),
        }
    }
}

#[test]
fn bucket_list_rejects_non_positive_and_non_finite() {
    for (buckets, expected_value) in [
        (vec![0.0, 1.0], "0"),
        (vec![-1.0, 1.0], "-1"),
        (vec![f64::NAN], "NaN"),
        (vec![f64::INFINITY], "inf"),
    ] {
        match MetricInstrument::from_spec(histogram_step(Some(buckets))) {
            Err(MetricStepError::InvalidBucket {
                instrument,
                index,
                value,
            }) => {
                assert_eq!(instrument, "order_value_usd");
                assert_eq!(index, 0);
                assert_eq!(value, expected_value);
            }
            other => panic!("expected InvalidBucket for {expected_value}, got {other:?}"),
        }
    }
}

#[test]
fn bucket_count_is_capped() {
    let twenty_one: Vec<f64> = (1..=21).map(f64::from).collect();
    match MetricInstrument::from_spec(histogram_step(Some(twenty_one))) {
        Err(MetricStepError::TooManyBuckets {
            instrument,
            count,
            max,
        }) => {
            assert_eq!(instrument, "order_value_usd");
            assert_eq!(count, 21);
            assert_eq!(max, 20);
        }
        other => panic!("expected TooManyBuckets, got {other:?}"),
    }

    let twenty: Vec<f64> = (1..=20).map(f64::from).collect();
    assert!(
        MetricInstrument::from_spec(histogram_step(Some(twenty))).is_ok(),
        "a bucket list at the cap is valid"
    );
}

#[test]
fn explicit_empty_bucket_list_is_rejected() {
    match MetricInstrument::from_spec(histogram_step(Some(Vec::new()))) {
        Err(MetricStepError::EmptyBucketList { instrument }) => {
            assert_eq!(instrument, "order_value_usd");
        }
        other => panic!("expected EmptyBucketList, got {other:?}"),
    }

    assert!(
        MetricInstrument::from_spec(histogram_step(None)).is_ok(),
        "an omitted `buckets` field uses the backend default"
    );
}

#[test]
fn configured_buckets_are_kept_on_the_histogram_instrument() {
    let instrument = MetricInstrument::from_spec(histogram_step(Some(vec![0.5, 5.0, 50.0])))
        .expect("strictly increasing positive buckets must validate");
    let histogram = instrument
        .histogram
        .as_ref()
        .expect("histogram instrument present");
    assert_eq!(
        histogram.buckets.as_deref(),
        Some(&[0.5, 5.0, 50.0][..]),
        "the declared boundaries are stored on the instrument"
    );
}

#[test]
fn camel_error_variant_name_and_clone() {
    let err = CamelError::UserMetric(MetricStepError::InstrumentMissing);

    assert_eq!(err.variant_name(), "UserMetric");
    assert_eq!(err.classify(), "config");
    assert!(
        matches!(
            err.clone(),
            CamelError::UserMetric(MetricStepError::InstrumentMissing)
        ),
        "clone must preserve the wrapped metric error"
    );
}

/// One recorded emission: name, value, and labels sorted by label key.
#[derive(Debug, Clone, PartialEq)]
struct Recorded {
    name: String,
    value: f64,
    labels: Vec<(String, String)>,
}

/// A collector that records user-instrument emissions for assertions.
#[derive(Default)]
struct RecordingMetrics {
    counters: Mutex<Vec<Recorded>>,
    histograms: Mutex<Vec<Recorded>>,
    declared: Mutex<Vec<(String, Vec<f64>)>>,
}

impl RecordingMetrics {
    fn counters(&self) -> Vec<Recorded> {
        self.counters
            .lock()
            .expect("counter recording mutex poisoned")
            .clone()
    }

    fn histograms(&self) -> Vec<Recorded> {
        self.histograms
            .lock()
            .expect("histogram recording mutex poisoned")
            .clone()
    }

    fn declarations(&self) -> Vec<(String, Vec<f64>)> {
        self.declared
            .lock()
            .expect("declaration recording mutex poisoned")
            .clone()
    }
}

/// Copy the borrowed label pairs into owned test values.
fn label_pairs(labels: &[(&str, &str)]) -> Vec<(String, String)> {
    labels
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

impl MetricsCollector for RecordingMetrics {
    fn record_exchange_duration(&self, _route_id: &str, _duration: Duration) {}

    fn increment_errors(&self, _route_id: &str, _error_type: &str) {}

    fn increment_exchanges(&self, _route_id: &str) {}

    fn set_queue_depth(&self, _queue: &str, _depth: usize) {}

    fn record_circuit_breaker_change(&self, _route_id: &str, _from: &str, _to: &str) {}

    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        self.counters
            .lock()
            .expect("counter recording mutex poisoned")
            .push(Recorded {
                name: name.to_string(),
                value,
                labels: label_pairs(labels),
            });
    }

    fn record_histogram(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        self.histograms
            .lock()
            .expect("histogram recording mutex poisoned")
            .push(Recorded {
                name: name.to_string(),
                value,
                labels: label_pairs(labels),
            });
    }

    fn declare_histogram(&self, name: &str, buckets: &[f64]) {
        self.declared
            .lock()
            .expect("declaration recording mutex poisoned")
            .push((name.to_string(), buckets.to_vec()));
    }
}

/// Build a processor from `spec`, emitting into `collector`.
fn processor_for(spec: MetricStepSpec, collector: &Arc<RecordingMetrics>) -> MetricProcessor {
    MetricProcessor::new(
        MetricInstrument::from_spec(spec).expect("test spec must validate"),
        Arc::clone(collector) as Arc<dyn MetricsCollector>,
    )
}

/// Drive one exchange through `processor`, asserting the route never fails.
async fn process(processor: &mut MetricProcessor, exchange: Exchange) -> Exchange {
    processor
        .ready()
        .await
        .expect("metric processor is always ready")
        .call(exchange)
        .await
        .expect("metric emission never fails the route")
}

/// An exchange carrying `value` under header `key`.
fn exchange_with_header(key: &str, value: impl Into<Value>) -> Exchange {
    let mut message = Message::default();
    message.set_header(key, value);
    Exchange::new(message)
}

/// An exchange carrying `value` under property `key`.
fn exchange_with_property(key: &str, value: impl Into<Value>) -> Exchange {
    let mut exchange = Exchange::new(Message::default());
    exchange.set_property(key, value);
    exchange
}

#[tokio::test]
async fn label_expression_from_a_header_is_mapped_through_the_closed_set() {
    let collector = Arc::new(RecordingMetrics::default());
    let spec = step_with_counter(counter_with_labels([(
        "channel",
        LabelExpr::Projected(ProjectedLabel {
            header: Some("order.channel".to_string()),
            property: None,
            values: vec!["web".to_string(), "mobile".to_string()],
        }),
    )]));
    let mut processor = processor_for(spec, &collector);

    let ten_k = "x".repeat(10 * 1024);
    for value in ["web", "mobile", "partner", "", ten_k.as_str()] {
        process(&mut processor, exchange_with_header("order.channel", value)).await;
    }

    let recorded = collector.counters();
    assert_eq!(recorded.len(), 5, "one counter emission per exchange");
    assert!(
        recorded.iter().all(|record| record.name == "orders_total"),
        "every emission carries the operator-declared name: {recorded:?}"
    );
    let labels: Vec<&str> = recorded
        .iter()
        .map(|record| record.labels[0].1.as_str())
        .collect();
    assert_eq!(
        labels,
        ["web", "mobile", "other", "other", "other"],
        "undeclared, empty, and 10 KB values all map to `other`"
    );
}

#[tokio::test]
async fn no_code_path_passes_a_raw_string_label() {
    let ten_k = "x".repeat(10 * 1024);
    let corpus = [
        "web",
        "mobile",
        "partner",
        "",
        "Web",
        "web ",
        "café",
        ten_k.as_str(),
    ];
    let collector = Arc::new(RecordingMetrics::default());
    let projection = || {
        LabelExpr::Projected(ProjectedLabel {
            header: Some("channel".to_string()),
            property: None,
            values: vec!["web".to_string(), "mobile".to_string()],
        })
    };

    let mut header_processor = processor_for(
        step_with_counter(counter_with_labels([("channel", projection())])),
        &collector,
    );
    for value in corpus {
        process(
            &mut header_processor,
            exchange_with_header("channel", value),
        )
        .await;
    }

    let mut property_processor = processor_for(
        step_with_counter(counter_with_labels([(
            "channel",
            LabelExpr::Projected(ProjectedLabel {
                header: None,
                property: Some("channel".to_string()),
                values: vec!["web".to_string(), "mobile".to_string()],
            }),
        )])),
        &collector,
    );
    for value in corpus {
        process(
            &mut property_processor,
            exchange_with_property("channel", value),
        )
        .await;
    }

    let recorded = collector.counters();
    assert_eq!(
        recorded.len(),
        2 * corpus.len(),
        "header and property sources each emit once per exchange"
    );
    for record in &recorded {
        assert_eq!(record.labels.len(), 1, "one declared label: {record:?}");
        let (key, value) = &record.labels[0];
        assert_eq!(key, "channel");
        assert!(
            matches!(value.as_str(), "web" | "mobile" | "other"),
            "raw exchange text reached the collector: {value:?}"
        );
    }
}

#[tokio::test]
async fn histogram_clamps_and_skips() {
    let collector = Arc::new(RecordingMetrics::default());
    let spec = step_with_histogram(histogram_with("v", 1000.0));
    let mut processor = processor_for(spec, &collector);

    // String observation above the bound clamps.
    process(&mut processor, exchange_with_header("v", "2500")).await;
    // Numeric observation passes through unclamped.
    process(&mut processor, exchange_with_header("v", 12.5)).await;
    // A negative observation clamps to zero.
    process(&mut processor, exchange_with_header("v", -5.0)).await;
    // Non-numeric and missing observations are skipped without a record.
    process(&mut processor, exchange_with_header("v", "nope")).await;
    process(&mut processor, Exchange::new(Message::default())).await;

    let recorded = collector.histograms();
    assert_eq!(
        recorded.len(),
        3,
        "skipped observations emit nothing: {recorded:?}"
    );
    assert_eq!(recorded[0].name, "order_value_usd");
    assert_eq!(recorded[0].value, 1000.0, "2500 clamps to max");
    assert_eq!(
        recorded[1].value, 12.5,
        "numeric observation passes through"
    );
    assert_eq!(recorded[2].value, 0.0, "-5 clamps to zero");

    let histogram = processor
        .instrument
        .histogram
        .as_ref()
        .expect("histogram instrument present");
    assert!(
        histogram.warned.load(Ordering::Relaxed),
        "the first skip must arm the one-shot warning"
    );

    let exchange = Exchange::new(Message::default());
    let correlation_id = exchange.correlation_id().to_string();
    let returned = processor
        .oneshot(exchange)
        .await
        .expect("a skipped observation still completes the exchange");
    assert_eq!(
        returned.correlation_id(),
        correlation_id,
        "the exchange passes through unchanged"
    );
}

#[tokio::test]
async fn counter_defaults_to_one_and_never_reads_exchange() {
    let spec: MetricStepSpec = serde_json::from_value(json!({
        "inc": {"name": "orders_total"}
    }))
    .expect("a counter without `by` deserializes");
    assert_eq!(
        spec.inc.as_ref().expect("counter present").by,
        1,
        "omitted `by` defaults to one"
    );

    let collector = Arc::new(RecordingMetrics::default());
    let mut processor = processor_for(spec, &collector);
    process(&mut processor, exchange_with_header("big", 999)).await;

    let recorded = collector.counters();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].value, 1.0,
        "exchange data must never raise a counter value"
    );
    assert!(recorded[0].labels.is_empty(), "no labels declared");
}

#[tokio::test]
async fn literal_label_is_emitted_verbatim_never_interpreted() {
    let collector = Arc::new(RecordingMetrics::default());
    let spec = step_with_counter(counter_with_labels([(
        "outcome",
        LabelExpr::Literal("${header.x}".to_string()),
    )]));
    let mut processor = processor_for(spec, &collector);

    process(&mut processor, exchange_with_header("x", "EVIL")).await;

    let recorded = collector.counters();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].labels,
        vec![("outcome".to_string(), "${header.x}".to_string())],
        "a literal is a declared constant, not a Simple expression"
    );
}

#[tokio::test]
async fn projection_values_are_strings_and_missing_values_is_a_named_error() {
    // Values are strings: a quoted number matches the scalar text of a
    // numeric header (200 -> "200").
    let spec: MetricStepSpec = serde_json::from_value(json!({
        "inc": {
            "name": "orders_total",
            "labels": {
                "code": {"header": "code", "values": ["200", "404"]}
            }
        }
    }))
    .expect("quoted numeric values deserialize");

    let collector = Arc::new(RecordingMetrics::default());
    let processor = MetricProcessor::new(
        MetricInstrument::from_spec(spec).expect("spec validates"),
        Arc::clone(&collector) as Arc<dyn MetricsCollector>,
    );
    let mut processor = processor;
    process(&mut processor, exchange_with_header("code", 200)).await;
    let recorded = collector.counters();
    assert_eq!(
        recorded[0].labels,
        vec![("code".to_string(), "200".to_string())]
    );

    // A projection without `values` now deserializes and fails with the named
    // load error instead of a generic untagged-enum parse failure.
    let spec: MetricStepSpec = serde_json::from_value(json!({
        "inc": {"name": "orders_total", "labels": {"code": {"header": "code"}}}
    }))
    .expect("a projection without values still deserializes");
    assert!(matches!(
        MetricInstrument::from_spec(spec),
        Err(MetricStepError::EmptyValueSet { .. })
    ));
}

#[test]
fn empty_literal_label_is_rejected() {
    let spec = step_with_counter(counter_with_labels([(
        "outcome",
        LabelExpr::Literal(String::new()),
    )]));
    assert!(matches!(
        MetricInstrument::from_spec(spec),
        Err(MetricStepError::EmptyValue { .. })
    ));
}

#[test]
fn configured_buckets_are_declared_when_the_processor_is_built() {
    let collector = Arc::new(RecordingMetrics::default());
    let instrument = MetricInstrument::from_spec(histogram_step(Some(vec![0.5, 5.0, 50.0])))
        .expect("a configured histogram validates");

    let _processor = MetricProcessor::new(
        instrument,
        Arc::clone(&collector) as Arc<dyn MetricsCollector>,
    );

    assert_eq!(
        collector.declarations(),
        vec![("order_value_usd".to_string(), vec![0.5, 5.0, 50.0])],
        "the configured bucket list is declared exactly once at build time"
    );
}

#[test]
fn unconfigured_histogram_declares_nothing() {
    let collector = Arc::new(RecordingMetrics::default());
    let instrument =
        MetricInstrument::from_spec(histogram_step(None)).expect("a default histogram validates");

    let _processor = MetricProcessor::new(
        instrument,
        Arc::clone(&collector) as Arc<dyn MetricsCollector>,
    );

    assert!(
        collector.declarations().is_empty(),
        "an absent bucket list leaves aggregation to the backend"
    );
}
