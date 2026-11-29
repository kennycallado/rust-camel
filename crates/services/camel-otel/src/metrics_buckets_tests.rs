//! Task 3.1 tests: pre-start histogram bucket declarations become a meter
//! provider view; declarations after start are refused with one warning.
//!
//! `OtelMetrics` cannot mutate a built `SdkMeterProvider`, so the declared
//! boundaries are registered as a view when `OtelService::start()` builds the
//! provider. These tests exercise the view directly with an in-memory exporter
//! and pin the first-declaration-wins / warn-once contract.

use super::*;
use camel_api::MetricsCollector;
use opentelemetry::metrics::MeterProvider;
use opentelemetry_sdk::metrics::InMemoryMetricExporter;
use opentelemetry_sdk::metrics::PeriodicReader;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::metrics::data::AggregatedMetrics;
use opentelemetry_sdk::metrics::data::Histogram;
use opentelemetry_sdk::metrics::data::MetricData;

/// Metric name asserted on. `normalize_otel_name("order_value_usd")` yields it.
const ORDER_VALUE_USD: &str = "camel.order.value.usd";

/// Find the exported f64 histogram for `name`, returning its single data
/// point's `(bounds, bucket_counts)`.
fn exported_histogram(
    exporter: &InMemoryMetricExporter,
    name: &str,
) -> Option<(Vec<f64>, Vec<u64>)> {
    let finished = exporter.get_finished_metrics().expect("finished metrics");
    let mut found = None;
    for resource_metrics in &finished {
        for scope_metrics in resource_metrics.scope_metrics() {
            for metric in scope_metrics.metrics() {
                if metric.name() != name {
                    continue;
                }
                let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
                    panic!("expected an f64 histogram for `{name}`");
                };
                let histogram: &Histogram<f64> = histogram;
                for point in histogram.data_points() {
                    found = Some((
                        point.bounds().collect::<Vec<f64>>(),
                        point.bucket_counts().collect::<Vec<u64>>(),
                    ));
                }
            }
        }
    }
    found
}

#[test]
fn otel_view_applies_declared_buckets() {
    let metrics = OtelMetrics::new("t");
    metrics.declare_histogram("order_value_usd", &[1000.0, 100000.0, 1000000.0]);

    // `InMemoryMetricExporter` is a push exporter, so wrap it in a periodic
    // reader and flush explicitly.
    let exporter = InMemoryMetricExporter::default();
    let reader = PeriodicReader::builder(exporter.clone()).build();
    let provider = SdkMeterProvider::builder()
        .with_reader(reader)
        .with_view(histogram_view(metrics.seal_and_snapshot_declared_buckets()))
        .build();

    provider
        .meter("test")
        .f64_histogram(ORDER_VALUE_USD)
        .build()
        .record(250000.0, &[]);
    provider.force_flush().expect("flush");

    let (bounds, counts) =
        exported_histogram(&exporter, ORDER_VALUE_USD).expect("histogram metric must be exported");
    assert_eq!(
        bounds,
        vec![1000.0, 100000.0, 1000000.0],
        "declared boundaries must reach the exported histogram"
    );
    assert_eq!(
        counts.len(),
        bounds.len() + 1,
        "a histogram of n bounds has n + 1 buckets: {counts:?}"
    );
    assert_eq!(
        counts[2], 1,
        "250000 must land in the 1000000 bucket: {counts:?}"
    );
}

#[test]
fn otel_service_provider_builder_applies_declared_buckets() {
    let metrics = OtelMetrics::new("t");
    metrics.declare_histogram("order_value_usd", &[1000.0, 100000.0, 1000000.0]);
    let declared = metrics.seal_and_snapshot_declared_buckets();

    let exporter = InMemoryMetricExporter::default();
    let reader = PeriodicReader::builder(exporter.clone()).build();
    let provider = build_meter_provider(
        opentelemetry_sdk::resource::Resource::builder().build(),
        reader,
        declared,
    );

    provider
        .meter("test")
        .f64_histogram(ORDER_VALUE_USD)
        .build()
        .record(250000.0, &[]);
    provider.force_flush().expect("flush");

    let (bounds, counts) =
        exported_histogram(&exporter, ORDER_VALUE_USD).expect("histogram metric must be exported");
    assert_eq!(
        bounds,
        vec![1000.0, 100000.0, 1000000.0],
        "the service wiring must apply declared boundaries through the provider view"
    );
    assert_eq!(
        counts[2], 1,
        "250000 must land in the 1000000 bucket: {counts:?}"
    );
}

#[test]
fn otel_declaration_after_start_is_refused() {
    let metrics = OtelMetrics::new("t");
    metrics.mark_started();
    metrics.declare_histogram("order_value_usd", &[1.0, 10.0]);

    assert!(
        metrics.seal_and_snapshot_declared_buckets().is_empty(),
        "a post-start declaration cannot reach the built provider and must not be stored"
    );
    assert!(
        metrics.warned.contains("buckets:camel.order.value.usd"),
        "the refusal must warn once under the buckets:<name> key"
    );
}

#[test]
fn otel_identical_declaration_is_stable() {
    let metrics = OtelMetrics::new("t");
    metrics.declare_histogram("order_value_usd", &[1.0, 10.0]);
    metrics.declare_histogram("order_value_usd", &[1.0, 10.0]);

    let declared = metrics.seal_and_snapshot_declared_buckets();
    assert_eq!(declared.len(), 1, "re-declaration must not add entries");
    assert_eq!(declared[0].0, "camel.order.value.usd");
    assert_eq!(declared[0].1.as_ref(), &[1.0, 10.0]);
}

#[test]
fn otel_identical_declaration_after_start_is_silent() {
    let metrics = OtelMetrics::new("t");
    metrics.declare_histogram("order_value_usd", &[1.0, 10.0]);
    let before = metrics.seal_and_snapshot_declared_buckets();

    metrics.mark_started();
    metrics.declare_histogram("order_value_usd", &[1.0, 10.0]);

    let after = metrics.seal_and_snapshot_declared_buckets();
    assert_eq!(after.len(), before.len());
    assert_eq!(after[0].0, before[0].0);
    assert_eq!(after[0].1.as_ref(), before[0].1.as_ref());
    assert!(
        !metrics.warned.iter().any(|key| key.starts_with("buckets:")),
        "an identical re-declaration after start must stay silent"
    );
}
