//! Telemetry emission proof: the public YAML route surface drives the real
//! Prometheus registry and the real `OtelMetrics` collector, exported through
//! `InMemoryMetricExporter`.
//!
//! Every test asserts the backend's own capture — there is no fake collector on
//! either side. The OTel meter provider is process-global, so
//! `GLOBAL_METER_LOCK` serializes the tests and every test starts by taking the
//! guard.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use camel_api::{Exchange, Lifecycle, Message, MetricsCollector};
use camel_component_api::NoOpComponentContext;
use camel_component_direct::DirectComponent;
use camel_core::{CamelContext, TracerConfig};
use camel_otel::OtelMetrics;
use camel_prometheus::PrometheusMetrics;
use opentelemetry::global;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::resource::Resource;
use serde_json::json;
use tower::ServiceExt;

/// Serializes the suite: the OTel meter provider is process-global, so two
/// tests installing one at the same time would observe each other's
/// instruments.
static GLOBAL_METER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Service name shared by every harness, so exported scope names are stable.
const SERVICE_NAME: &str = "telemetry-emission-proof";

// ---------------------------------------------------------------------------
// Lifecycle stand-in for the OTel collector
// ---------------------------------------------------------------------------

/// Mirrors how `OtelService` exposes its collector: a `Lifecycle` whose
/// `as_metrics_collector` returns the real `OtelMetrics` instance. The harness
/// installs its own meter provider, so start/stop are no-ops here.
struct OtelCollectorLifecycle {
    collector: Arc<OtelMetrics>,
}

#[async_trait]
impl Lifecycle for OtelCollectorLifecycle {
    fn name(&self) -> &str {
        "otel-collector-stand-in"
    }

    async fn start(&mut self) -> Result<(), camel_api::CamelError> {
        Ok(())
    }

    async fn stop(&mut self) -> Result<(), camel_api::CamelError> {
        Ok(())
    }

    fn as_metrics_collector(&self) -> Option<Arc<dyn MetricsCollector>> {
        Some(Arc::clone(&self.collector) as Arc<dyn MetricsCollector>)
    }
}

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// A started context wired to both real backends plus the in-memory OTel
/// exporter its provider pushes to.
struct ProofHarness {
    ctx: CamelContext,
    prom: Arc<PrometheusMetrics>,
    exporter: InMemoryMetricExporter,
    /// `None` once shutdown has run, so `stop` and `Drop` never shut the
    /// provider down twice.
    provider: Option<SdkMeterProvider>,
}

impl ProofHarness {
    /// Builds the two collectors, loads `routes_yaml` into a started context,
    /// and installs the OTel meter provider from the collector's declared
    /// buckets — the exact `OtelService::start()` sequence without OTLP.
    async fn build(routes_yaml: &str) -> Self {
        let prom = Arc::new(PrometheusMetrics::new());
        let otel = Arc::new(OtelMetrics::new(SERVICE_NAME));

        let mut ctx = CamelContext::builder()
            .metrics(Arc::clone(&prom) as Arc<dyn MetricsCollector>)
            .build()
            .await
            .expect("context builds with the Prometheus collector");
        ctx.add_lifecycle(OtelCollectorLifecycle {
            collector: Arc::clone(&otel),
        });
        ctx.set_tracer_config(TracerConfig {
            pipeline_enabled: true,
            ..Default::default()
        })
        .await;
        ctx.register_component(DirectComponent::new());

        let definitions = camel_dsl::parse_yaml(routes_yaml).expect("route YAML parses");
        for definition in definitions {
            ctx.add_route_definition(definition)
                .await
                .expect("route definition registers");
        }

        let exporter = InMemoryMetricExporter::default();
        let reader = PeriodicReader::builder(exporter.clone()).build();
        let provider = camel_otel::metrics::build_meter_provider(
            Resource::builder().build(),
            reader,
            otel.seal_and_snapshot_declared_buckets(),
        );
        global::set_meter_provider(provider.clone());
        otel.mark_started();

        ctx.start().await.expect("context starts");

        Self {
            ctx,
            prom,
            exporter,
            provider: Some(provider),
        }
    }

    /// Drives one exchange through `direct:start` and returns the result.
    async fn run_one(&self, exchange: Exchange) -> Exchange {
        let producer_ctx = self.ctx.producer_context();
        let component = self
            .ctx
            .registry()
            .get("direct")
            .expect("direct component is registered");
        let endpoint = component
            .create_endpoint("direct:start", &self.ctx)
            .expect("direct endpoint resolves");
        let producer = endpoint
            .create_producer(Arc::new(NoOpComponentContext), &producer_ctx)
            .expect("direct producer builds");
        producer
            .oneshot(exchange)
            .await
            .expect("direct producer processes the exchange")
    }

    /// Renders the Prometheus registry's own text exposition.
    fn prometheus_text(&self) -> String {
        self.prom.gather()
    }

    /// Captures exactly one OTel snapshot: clearing the exporter first keeps a
    /// second capture in one test from duplicating the first.
    fn otel_metrics(&self) -> Vec<ResourceMetrics> {
        self.exporter.reset();
        self.provider
            .as_ref()
            .expect("meter provider present")
            .force_flush()
            .expect("meter provider flush");
        self.exporter
            .get_finished_metrics()
            .expect("finished metrics")
    }

    /// Stops the context and shuts the provider down.
    async fn stop(mut self) {
        self.ctx.stop().await.expect("context stops");
        self.provider
            .take()
            .expect("meter provider present")
            .shutdown()
            .expect("meter provider shutdown");
    }
}

impl Drop for ProofHarness {
    fn drop(&mut self) {
        if let Some(provider) = self.provider.take() {
            let _ = provider.shutdown();
        }
    }
}

// ---------------------------------------------------------------------------
// OTel capture helpers
// ---------------------------------------------------------------------------

/// Returns the value of the `u64` sum data point named `name` whose attribute
/// map equals `attributes` exactly (no extra, no missing attributes).
fn otel_sum_point_value(
    metrics: &[ResourceMetrics],
    name: &str,
    attributes: &[(&str, &str)],
) -> Option<u64> {
    let expected: BTreeMap<String, String> = attributes
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();

    for resource_metrics in metrics {
        for scope_metrics in resource_metrics.scope_metrics() {
            for metric in scope_metrics.metrics() {
                if metric.name() != name {
                    continue;
                }
                let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
                    continue;
                };
                for point in sum.data_points() {
                    let observed: BTreeMap<String, String> = point
                        .attributes()
                        .map(|kv| (kv.key.as_str().to_string(), kv.value.as_str().into_owned()))
                        .collect();
                    if observed == expected {
                        return Some(point.value());
                    }
                }
            }
        }
    }
    None
}

/// One exported histogram data point: `(attributes, bounds, bucket_counts)`.
type HistogramPoint = (BTreeMap<String, String>, Vec<f64>, Vec<u64>);

/// Every `f64` histogram data point named `name`, as `(attributes, bounds,
/// bucket_counts)`. The counts include the implicit `+Inf` bucket, so a point
/// with `n` declared bounds reports `n + 1` counts.
fn otel_histogram_points(metrics: &[ResourceMetrics], name: &str) -> Vec<HistogramPoint> {
    let mut points = Vec::new();
    for resource_metrics in metrics {
        for scope_metrics in resource_metrics.scope_metrics() {
            for metric in scope_metrics.metrics() {
                if metric.name() != name {
                    continue;
                }
                let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
                    continue;
                };
                for point in histogram.data_points() {
                    let attributes: BTreeMap<String, String> = point
                        .attributes()
                        .map(|kv| (kv.key.as_str().to_string(), kv.value.as_str().into_owned()))
                        .collect();
                    points.push((
                        attributes,
                        point.bounds().collect(),
                        point.bucket_counts().collect(),
                    ));
                }
            }
        }
    }
    points
}

/// Every exported metric name, across all resources and scopes.
fn otel_metric_names(metrics: &[ResourceMetrics]) -> Vec<String> {
    metrics
        .iter()
        .flat_map(|resource_metrics| resource_metrics.scope_metrics())
        .flat_map(|scope_metrics| scope_metrics.metrics())
        .map(|metric| metric.name().to_string())
        .collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// The documented route shape: a counter with a literal label and a projected
/// label reaches both backends.
#[tokio::test]
async fn declared_counter_reaches_both_backends() {
    let _guard = GLOBAL_METER_LOCK.lock().await; // allow-test-wait: test-body serialization mutex, held for one test and released on scope exit; no contended production wait

    let yaml = r#"
routes:
  - id: proof-counter
    from: direct:start
    steps:
      - metric:
          inc:
            name: orders_total
            labels:
              outcome: success
              channel:
                header: order.channel
                values: [web, mobile]
"#;
    let harness = ProofHarness::build(yaml).await;

    let mut message = Message::new("payload");
    message.set_header("order.channel", json!("web"));
    harness.run_one(Exchange::new(message)).await;

    let text = harness.prometheus_text();
    let expected = r#"camel_orders_total{channel="web",outcome="success"} 1"#;
    assert!(
        text.lines().any(|line| line == expected),
        "Prometheus capture must carry `{expected}`; capture:\n{text}"
    );

    let otel = harness.otel_metrics();
    assert_eq!(
        otel_sum_point_value(
            &otel,
            "camel.orders.total",
            &[("channel", "web"), ("outcome", "success")]
        ),
        Some(1),
        "OTel capture must carry the counter with both attributes; names: {:?}",
        otel_metric_names(&otel)
    );

    harness.stop().await;
}

/// A label value outside the declared set, and a missing header, both resolve
/// to `other` — and the rejected value never reaches either backend.
#[tokio::test]
async fn undeclared_label_value_lands_in_other() {
    let _guard = GLOBAL_METER_LOCK.lock().await; // allow-test-wait: test-body serialization mutex, held for one test and released on scope exit; no contended production wait

    let yaml = r#"
routes:
  - id: proof-other
    from: direct:start
    steps:
      - metric:
          inc:
            name: orders_total
            labels:
              outcome: success
              channel:
                header: order.channel
                values: [web, mobile]
"#;
    let harness = ProofHarness::build(yaml).await;

    let mut partner = Message::new("payload");
    partner.set_header("order.channel", json!("partner"));
    harness.run_one(Exchange::new(partner)).await;
    harness
        .run_one(Exchange::new(Message::new("payload")))
        .await;

    let text = harness.prometheus_text();
    let expected = r#"camel_orders_total{channel="other",outcome="success"} 2"#;
    assert!(
        text.lines().any(|line| line == expected),
        "Prometheus capture must carry `{expected}`; capture:\n{text}"
    );
    assert!(
        !text.contains(r#"channel="partner""#),
        "the undeclared value must not reach Prometheus; capture:\n{text}"
    );

    let otel = harness.otel_metrics();
    assert_eq!(
        otel_sum_point_value(
            &otel,
            "camel.orders.total",
            &[("channel", "other"), ("outcome", "success")]
        ),
        Some(2),
        "OTel capture must carry the `other` bucket with value 2; names: {:?}",
        otel_metric_names(&otel)
    );

    let mut partner_seen = false;
    for resource_metrics in &otel {
        for scope_metrics in resource_metrics.scope_metrics() {
            for metric in scope_metrics.metrics() {
                if metric.name() != "camel.orders.total" {
                    continue;
                }
                let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else {
                    continue;
                };
                for point in sum.data_points() {
                    partner_seen |= point.attributes().any(|kv| kv.value.as_str() == "partner");
                }
            }
        }
    }
    assert!(
        !partner_seen,
        "no OTel data point may carry the undeclared value; names: {:?}",
        otel_metric_names(&otel)
    );

    harness.stop().await;
}

/// A `record` step's declared bucket list governs both backends: Prometheus
/// emits the declared `le` lines and the OTel view aggregates into the same
/// boundaries instead of the backend defaults.
#[tokio::test]
async fn declared_histogram_uses_the_configured_buckets() {
    let _guard = GLOBAL_METER_LOCK.lock().await; // allow-test-wait: test-body serialization mutex, held for one test and released on scope exit; no contended production wait

    let yaml = r#"
routes:
  - id: proof-histogram
    from: direct:start
    steps:
      - metric:
          record:
            name: order_value_usd
            buckets: [0.5, 5, 50, 500, 5000]
            value:
              header: order.value
              max: 1000
            labels:
              channel:
                header: order.channel
                values: [web, mobile]
"#;
    let harness = ProofHarness::build(yaml).await;

    let mut message = Message::new("payload");
    message.set_header("order.value", json!(7));
    message.set_header("order.channel", json!("web"));
    harness.run_one(Exchange::new(message)).await;

    let text = harness.prometheus_text();
    for expected in [
        r#"camel_order_value_usd_bucket{channel="web",le="50"} 1"#,
        r#"camel_order_value_usd_bucket{channel="web",le="5"} 0"#,
    ] {
        assert!(
            text.lines().any(|line| line == expected),
            "Prometheus capture must carry `{expected}`; capture:\n{text}"
        );
    }
    assert!(
        !text
            .lines()
            .any(|line| line.starts_with("camel_order_value_usd_bucket")
                && line.contains(r#"le="0.001""#)),
        "the declared `camel_order_value_usd` buckets must replace the defaults; capture:\n{text}"
    );

    let otel = harness.otel_metrics();
    let points = otel_histogram_points(&otel, "camel.order.value.usd");
    assert_eq!(
        points.len(),
        1,
        "exactly one histogram point expected; names: {:?}",
        otel_metric_names(&otel)
    );
    let (attributes, bounds, bucket_counts) = &points[0];
    let expected_attributes = BTreeMap::from([(String::from("channel"), String::from("web"))]);
    assert_eq!(
        attributes, &expected_attributes,
        "the histogram point carries exactly the declared label"
    );
    assert_eq!(
        bounds,
        &[0.5, 5.0, 50.0, 500.0, 5000.0],
        "OTel bounds must be the declared ones, not the backend defaults"
    );
    assert_eq!(
        bucket_counts.len(),
        6,
        "five declared bounds yield five buckets plus the implicit +Inf bucket"
    );
    assert_eq!(
        bucket_counts[1], 0,
        "the (0.5, 5] bucket must stay empty for a 7.0 observation: {bucket_counts:?}"
    );
    assert_eq!(
        bucket_counts[2], 1,
        "the (5, 50] bucket must count the 7.0 observation: {bucket_counts:?}"
    );

    harness.stop().await;
}

/// The engine exchange family carries the route dimension on both backends,
/// while a user instrument carries exactly the labels its author declared —
/// an empty set stays empty and a declared `route` literal stays a user label.
#[tokio::test]
async fn route_label_is_present_on_both_backends() {
    let _guard = GLOBAL_METER_LOCK.lock().await; // allow-test-wait: test-body serialization mutex, held for one test and released on scope exit; no contended production wait

    let yaml = r#"
routes:
  - id: proof-route
    from: direct:start
    steps:
      - metric:
          inc:
            name: route_probe_total
      - metric:
          inc:
            name: routed_probe_total
            labels:
              route: proof-route
"#;
    let harness = ProofHarness::build(yaml).await;

    harness
        .run_one(Exchange::new(Message::new("payload")))
        .await;

    let text = harness.prometheus_text();
    for expected in [
        "camel_route_probe_total 1",
        r#"camel_routed_probe_total{route="proof-route"} 1"#,
    ] {
        assert!(
            text.lines().any(|line| line == expected),
            "Prometheus capture must carry `{expected}`; capture:\n{text}"
        );
    }
    assert!(
        text.contains(r#"camel_exchanges_total{route="proof-route"}"#),
        "the engine exchange family must carry the route label; capture:\n{text}"
    );

    let otel = harness.otel_metrics();
    let names = otel_metric_names(&otel);
    let exchanges = otel_sum_point_value(
        &otel,
        "camel.exchanges.total",
        &[("route.id", "proof-route")],
    );
    assert!(
        exchanges.is_some_and(|value| value >= 1),
        "the engine exchange family must carry the `route.id` attribute; \
         captured value: {exchanges:?}, names: {names:?}"
    );
    assert_eq!(
        otel_sum_point_value(&otel, "camel.route.probe.total", &[]),
        Some(1),
        "a user instrument without declared labels must carry exactly the empty \
         attribute set; names: {names:?}"
    );
    assert_eq!(
        otel_sum_point_value(
            &otel,
            "camel.routed.probe.total",
            &[("route", "proof-route")]
        ),
        Some(1),
        "a user-declared `route` label must be the only attribute on the \
         instrument; names: {names:?}"
    );

    harness.stop().await;
}

/// The instrument name comes from the route configuration only: exchange
/// headers that look like name sources are inert data.
#[tokio::test]
async fn instrument_name_comes_from_config_not_exchange_data() {
    let _guard = GLOBAL_METER_LOCK.lock().await; // allow-test-wait: test-body serialization mutex, held for one test and released on scope exit; no contended production wait

    let yaml = r#"
routes:
  - id: proof-name
    from: direct:start
    steps:
      - metric:
          inc:
            name: orders_total
"#;
    let harness = ProofHarness::build(yaml).await;

    let mut message = Message::new("evil_total");
    message.set_header("metric.name", json!("evil_total"));
    message.set_header("instrument.name", json!("camel_evil_total"));
    harness.run_one(Exchange::new(message)).await;

    let text = harness.prometheus_text();
    assert!(
        text.lines().any(|line| line == "camel_orders_total 1"),
        "Prometheus capture must carry the configured name; capture:\n{text}"
    );
    assert!(
        !text.contains("evil"),
        "exchange data must never become a Prometheus name; capture:\n{text}"
    );

    let otel = harness.otel_metrics();
    let names = otel_metric_names(&otel);
    assert!(
        names.iter().any(|name| name == "camel.orders.total"),
        "OTel capture must carry the configured name; names: {names:?}"
    );
    assert!(
        !names.iter().any(|name| name.contains("evil")),
        "exchange data must never become an OTel name; names: {names:?}"
    );

    harness.stop().await;
}
