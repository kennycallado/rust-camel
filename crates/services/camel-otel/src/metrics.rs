//! OpenTelemetry metrics implementation for rust-camel
//!
//! This module provides `OtelMetrics`, an implementation of the `MetricsCollector`
//! trait that integrates with OpenTelemetry for distributed metrics collection.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use camel_api::config_instruments::ConfigInstrumentKind;
use camel_api::config_instruments::DeclaredInstrument;
use camel_api::metrics::MetricsCollector;
use opentelemetry::InstrumentationScope;
use opentelemetry::KeyValue;
use opentelemetry::global;
use opentelemetry::metrics::{Counter, Histogram, Meter, UpDownCounter};
use opentelemetry_sdk::metrics::Aggregation;
use opentelemetry_sdk::metrics::Instrument;
use opentelemetry_sdk::metrics::InstrumentKind;
use opentelemetry_sdk::metrics::PeriodicReader;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::metrics::Stream;
use opentelemetry_sdk::metrics::exporter::PushMetricExporter;
use opentelemetry_sdk::resource::Resource;

/// Normalize a dynamic metric name for OTel: prepend `camel.` if missing,
/// convert `_` to `.` to match the dotted convention (`camel.exchanges.total`).
fn normalize_otel_name(name: &str) -> String {
    let dotted = name.replace('_', ".");
    if dotted.starts_with("camel.") {
        dotted
    } else {
        format!("camel.{dotted}")
    }
}

// Must stay identical to camel-prometheus counterparts (spec D5/D10 symmetry).

/// Validate a counter value for OTel: must be finite, non-negative, integer.
fn counter_value_ok(v: f64) -> bool {
    !v.is_nan() && v >= 0.0 && v.fract() == 0.0
}

/// Sort label pairs by key (mirrors the Prometheus path for behavioral parity).
fn sort_label_pairs<'a>(labels: &'a [(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut pairs = labels.to_vec();
    pairs.sort_by(|a, b| a.0.cmp(b.0));
    pairs
}

mod metric_names {
    pub const EXCHANGES_TOTAL: &str = "camel.exchanges.total";
    pub const ERRORS_TOTAL: &str = "camel.errors.total";
    pub const EXCHANGE_DURATION_SECONDS: &str = "camel.exchange.duration.seconds";
    pub const QUEUE_DEPTH: &str = "camel.queue.depth";
    pub const CIRCUIT_BREAKER_STATE: &str = "camel.circuit.breaker.state";
}

mod attribute_keys {
    pub const ROUTE_ID: &str = "route.id";
    pub const ERROR_TYPE: &str = "error.type";
    /// Buffered-stage identifier (`seda:<endpoint>`, `aggregator:<route>`,
    /// `resequencer:<route>`) — the queue-depth series' dimension.
    pub const QUEUE: &str = "queue";
}

struct MetricInstruments {
    exchanges_total: Counter<u64>,
    errors_total: Counter<u64>,
    exchange_duration_seconds: Histogram<f64>,
    queue_depth: UpDownCounter<i64>,
    circuit_breaker_state: UpDownCounter<i64>,
}

/// OpenTelemetry metrics collector for rust-camel
///
/// Uses lazy initialization - instruments are created on first use to ensure
/// the global meter provider is configured (by OtelService::start()) before use.
pub struct OtelMetrics {
    service_name: Arc<str>,
    /// Set to true by `mark_started()` after the global `MeterProvider` is
    /// installed (audit-fix-otel-lifecycle task 1.1). All instrument and meter
    /// resolution is gated on this flag so pre-start recording cannot bind
    /// permanently to the no-op provider (FC-LAZY-CACHE-STALE-BINDING).
    started: AtomicBool,
    instruments: OnceLock<MetricInstruments>,
    /// Cached meter for dynamic instruments — resolved once to prevent
    /// provider fragmentation (D5). Must use the same scope as `instruments`.
    meter: OnceLock<opentelemetry::metrics::Meter>,
    queue_depths: std::sync::Mutex<HashMap<String, i64>>,
    cb_states: std::sync::Mutex<HashMap<String, i64>>,
    /// Lazy cache for dynamic counters keyed by normalized name.
    dyn_counters: dashmap::DashMap<String, Option<Counter<u64>>>,
    /// Lazy cache for dynamic histograms keyed by normalized name.
    dyn_histograms: dashmap::DashMap<String, Option<Histogram<f64>>>,
    /// Configured boundaries keyed by normalized name, shared with the single
    /// provider-build seal. Recorded before the meter provider is built and
    /// registered as a provider view; storage is deliberately NOT start-gated
    /// so pre-start declarations are collected.
    declared_buckets: std::sync::Mutex<DeclaredBuckets>,
    /// Context-declared instruments keyed by the raw user name. The unit is
    /// read at instrument creation; a declaration that arrives later cannot
    /// change an instrument that already exists.
    declarations: std::sync::Mutex<BTreeMap<String, DeclaredInstrument>>,
    /// Names that have already emitted a `warn!` — dedup per D7.
    warned: dashmap::DashSet<String>,
}

/// Declared histogram boundaries plus the seal that closes the set.
///
/// Sealing and snapshotting happen under the same lock, so a declaration can
/// never land between the provider's snapshot and the `started` flag: it either
/// makes the snapshot or it is refused with a warning.
#[derive(Default)]
struct DeclaredBuckets {
    sealed: bool,
    by_name: HashMap<String, Arc<[f64]>>,
}

impl OtelMetrics {
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into().into(),
            started: AtomicBool::new(false),
            instruments: OnceLock::new(),
            meter: OnceLock::new(),
            queue_depths: std::sync::Mutex::new(HashMap::new()),
            cb_states: std::sync::Mutex::new(HashMap::new()),
            dyn_counters: dashmap::DashMap::new(),
            dyn_histograms: dashmap::DashMap::new(),
            declared_buckets: std::sync::Mutex::new(DeclaredBuckets::default()),
            declarations: std::sync::Mutex::new(BTreeMap::new()),
            warned: dashmap::DashSet::new(),
        }
    }

    /// Mark the metrics collector as started. Called by `OtelService::start()`
    /// immediately after the global `MeterProvider` is installed. Recording
    /// before this is a silent no-op (audit-fix-otel-lifecycle, task 1.1).
    /// Exposed `pub` so integration tests that install their own provider can
    /// signal readiness without going through `OtelService::start()`; sealing
    /// here means such a caller has settled the configuration.
    pub fn mark_started(&self) {
        {
            let mut state = self
                .declared_buckets
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.sealed = true;
        }
        self.started.store(true, Ordering::Release);
    }

    fn instruments(&self) -> Option<&MetricInstruments> {
        if !self.started.load(Ordering::Acquire) {
            return None;
        }
        Some(self.instruments.get_or_init(|| {
            let meter = self.meter_inner();
            MetricInstruments {
                exchanges_total: meter
                    .u64_counter(metric_names::EXCHANGES_TOTAL)
                    .with_description("Total number of exchanges processed")
                    .with_unit("{exchange}")
                    .build(),
                errors_total: meter
                    .u64_counter(metric_names::ERRORS_TOTAL)
                    .with_description("Total number of errors")
                    .with_unit("{error}")
                    .build(),
                exchange_duration_seconds: meter
                    .f64_histogram(metric_names::EXCHANGE_DURATION_SECONDS)
                    .with_description("Exchange processing duration in seconds")
                    .with_unit("s")
                    .build(),
                queue_depth: meter
                    .i64_up_down_counter(metric_names::QUEUE_DEPTH)
                    .with_description("Current queue depth")
                    .with_unit("{item}")
                    .build(),
                circuit_breaker_state: meter
                    .i64_up_down_counter(metric_names::CIRCUIT_BREAKER_STATE)
                    .with_description("Circuit breaker state (0=closed, 1=open, 2=half_open)")
                    .with_unit("{state}")
                    .build(),
            }
        }))
    }
    /// Returns the cached meter for creating dynamic instruments.
    /// Resolved exactly once to prevent provider fragmentation (D5).
    /// Reuses the same InstrumentationScope as the fixed instruments so
    /// dynamic and fixed metrics share scope (no fragmentation).
    /// Start-gated: returns `None` before `mark_started()` so dynamic
    /// instruments cannot bind to the no-op provider.
    fn meter(&self) -> Option<&Meter> {
        if !self.started.load(Ordering::Acquire) {
            return None;
        }
        Some(self.meter_inner())
    }
    /// Un-gated meter resolution used by `instruments()`. Caller must ensure
    /// the start gate has already been passed (acquired the `started` flag).
    fn meter_inner(&self) -> &Meter {
        self.meter.get_or_init(|| {
            global::meter_with_scope(
                InstrumentationScope::builder(self.service_name.to_string()).build(),
            )
        })
    }

    /// Warn once (per normalized name) that a bucket declaration could not be
    /// applied to the already-built meter provider.
    fn warn_buckets_not_applied(&self, name: &str, normalized: &str) {
        if self.warned.insert(format!("buckets:{normalized}")) {
            tracing::warn!(
                name,
                "configured histogram buckets were not applied: the meter provider is already \
                 built; observations use the provider aggregation"
            );
        }
    }

    /// Warn once (per normalized name) that a declaration conflicts with
    /// boundaries already settled before the provider build.
    fn warn_bucket_conflict(&self, name: &str, normalized: &str) {
        if self.warned.insert(format!("buckets:{normalized}")) {
            tracing::warn!(
                name,
                "histogram bucket declaration ignored: boundaries for this name were already \
                 settled; restart to change buckets"
            );
        }
    }

    /// Warn once (per raw name) that a second, different declaration of the
    /// same instrument was ignored; the first declaration wins.
    fn warn_declaration_conflict(&self, name: &str) {
        if self.warned.insert(format!("declaration-conflict:{name}")) {
            tracing::warn!(
                name,
                "conflicting user instrument declaration ignored; the first declaration wins"
            );
        }
    }

    /// Warn once (per raw name) that a declaration arrived after the
    /// instrument was created, so its unit cannot be applied.
    fn warn_unit_not_applied(&self, declaration: &DeclaredInstrument) {
        if self.warned.insert(format!("unit:{}", declaration.name())) {
            tracing::warn!(
                name = declaration.name(),
                unit = declaration.unit().otel_unit(),
                "declared metric unit ignored: the instrument already exists; observations keep \
                 the unit it was created with"
            );
        }
    }

    /// The OTel unit of the context declaration for the raw user `name`, or
    /// `None` when the name is not declared.
    ///
    /// Read at instrument creation only: the SDK fixes an instrument's unit
    /// when it is built, so a later declaration cannot change it.
    fn declared_unit(&self, name: &str) -> Option<&'static str> {
        let declarations = self.declarations.lock().unwrap_or_else(|e| e.into_inner());
        declarations
            .get(name)
            .map(|declaration| declaration.unit().otel_unit())
    }

    /// Seals the declared set and returns a snapshot of normalized instrument
    /// names to boundaries.
    ///
    /// Sealing and cloning happen under one lock, so the snapshot is exactly
    /// the set of declarations the provider will see. Declarations made after
    /// the seal are refused. Consumed by `OtelService::start()` to register the
    /// provider view before the meter provider is built, and available to
    /// embedders that install their own provider before `mark_started()`.
    pub fn seal_and_snapshot_declared_buckets(&self) -> Vec<(String, Arc<[f64]>)> {
        let mut state = self
            .declared_buckets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.sealed = true;
        state
            .by_name
            .iter()
            .map(|(name, buckets)| (name.clone(), Arc::clone(buckets)))
            .collect()
    }
}

/// Builds the meter provider with the declared histogram boundaries applied as
/// a view; an empty declaration list adds no view.
///
/// The meter provider is immutable once built, so declarations must be turned
/// into a view here. Consumed by `OtelService::start()` and by embedders that
/// install their own provider before `mark_started()`.
///
/// Generic over the reader's exporter because `MetricReader` is not part of
/// `opentelemetry_sdk`'s public API without the
/// `experimental_metrics_custom_reader` feature; every production and test
/// reader used here is a `PeriodicReader`.
pub fn build_meter_provider<E: PushMetricExporter>(
    resource: Resource,
    reader: PeriodicReader<E>,
    declared: Vec<(String, Arc<[f64]>)>,
) -> SdkMeterProvider {
    let mut builder = SdkMeterProvider::builder()
        .with_resource(resource)
        .with_reader(reader);
    if !declared.is_empty() {
        builder = builder.with_view(histogram_view(declared));
    }
    builder.build()
}

/// Builds the SDK view that applies declared boundaries to dynamic histograms.
///
/// The meter provider is immutable once built, so the view must be registered
/// at construction time from the pre-start declarations.
pub(crate) fn histogram_view(
    declared: Vec<(String, Arc<[f64]>)>,
) -> impl Fn(&Instrument) -> Option<Stream> + Send + Sync + 'static {
    let declared: HashMap<String, Arc<[f64]>> = declared.into_iter().collect();
    move |instrument: &Instrument| {
        if instrument.kind() != InstrumentKind::Histogram {
            return None;
        }
        let bounds = declared.get(instrument.name())?;
        Stream::builder()
            .with_aggregation(Aggregation::ExplicitBucketHistogram {
                boundaries: bounds.to_vec(),
                record_min_max: true,
            })
            .build()
            .ok()
    }
}

impl Default for OtelMetrics {
    fn default() -> Self {
        Self::new("rust-camel")
    }
}

impl MetricsCollector for OtelMetrics {
    fn record_exchange_duration(&self, route_id: &str, duration: Duration) {
        let duration_secs = duration.as_secs_f64();
        let attributes = [KeyValue::new(
            attribute_keys::ROUTE_ID,
            route_id.to_string(),
        )];
        if let Some(inst) = self.instruments() {
            inst.exchange_duration_seconds
                .record(duration_secs, &attributes);
        }
    }

    fn increment_errors(&self, route_id: &str, error_type: &str) {
        let attributes = [
            KeyValue::new(attribute_keys::ROUTE_ID, route_id.to_string()),
            KeyValue::new(attribute_keys::ERROR_TYPE, error_type.to_string()),
        ];
        if let Some(inst) = self.instruments() {
            inst.errors_total.add(1, &attributes);
        }
    }

    fn increment_exchanges(&self, route_id: &str) {
        let attributes = [KeyValue::new(
            attribute_keys::ROUTE_ID,
            route_id.to_string(),
        )];
        if let Some(inst) = self.instruments() {
            inst.exchanges_total.add(1, &attributes);
        }
    }

    fn set_queue_depth(&self, queue: &str, depth: usize) {
        let depth_i64 = depth as i64;
        let mut map = self.queue_depths.lock().unwrap_or_else(|e| e.into_inner());
        let prev = map.insert(queue.to_string(), depth_i64).unwrap_or(0);
        let delta = depth_i64 - prev;
        drop(map);

        let attributes = [KeyValue::new(attribute_keys::QUEUE, queue.to_string())];
        if let Some(inst) = self.instruments() {
            inst.queue_depth.add(delta, &attributes);
        }
    }

    fn record_circuit_breaker_change(&self, route_id: &str, _from: &str, to: &str) {
        let to_value = match to.to_lowercase().as_str() {
            "closed" => 0i64,
            "open" => 1i64,
            "half_open" | "halfopen" => 2i64,
            _ => return,
        };

        let mut map = self.cb_states.lock().unwrap_or_else(|e| e.into_inner());
        let prev = map.insert(route_id.to_string(), to_value).unwrap_or(0);
        let delta = to_value - prev;
        drop(map);

        let attributes = [KeyValue::new(
            attribute_keys::ROUTE_ID,
            route_id.to_string(),
        )];

        if let Some(inst) = self.instruments() {
            inst.circuit_breaker_state.add(delta, &attributes);
        }
    }

    fn record_counter(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        // Start-gate: silent no-op before OtelService::start() installs the
        // global MeterProvider. Returned BEFORE any validation/normalization
        // so pre-start calls do not allocate, warn, or cache DashMap entries.
        let Some(meter) = self.meter() else {
            return;
        };
        if !counter_value_ok(value) {
            if self.warned.insert(name.to_string()) {
                tracing::warn!(
                    name,
                    value,
                    "dynamic counter value rejected (NaN/negative/non-integer); \
                     further rejections for this name will be silent"
                );
            }
            return;
        }
        let normalized = normalize_otel_name(name);
        if normalized != name && self.warned.insert(format!("sanitize:{name}")) {
            tracing::warn!(name, %normalized, "metric name sanitized for otel");
        }
        let sorted = sort_label_pairs(labels);
        let value_u64 = value as u64;
        let attributes: Vec<KeyValue> = sorted
            .iter()
            .map(|(k, v)| KeyValue::new((*k).to_string(), (*v).to_string()))
            .collect();

        use dashmap::mapref::entry::Entry;
        match self.dyn_counters.entry(normalized.clone()) {
            Entry::Occupied(o) => {
                if let Some(counter) = o.get().as_ref() {
                    counter.add(value_u64, &attributes);
                }
                // None = tombstone → skip silently
            }
            Entry::Vacant(v) => {
                let builder = meter.u64_counter(normalized.clone());
                // The declared unit is applied once, at creation: the SDK
                // fixes an instrument's unit when it is built.
                let counter = match self.declared_unit(name) {
                    Some(unit) => builder.with_unit(unit).build(),
                    None => builder.build(),
                };
                counter.add(value_u64, &attributes);
                v.insert(Some(counter));
            }
        }
    }

    /// Records a context instrument declaration.
    ///
    /// The declaration stores the unit applied at instrument creation and, for
    /// a histogram, feeds the declared-buckets set the provider view is built
    /// from. The first declaration of a name wins: an identical repeat is
    /// silent, a different one warns once.
    fn declare_instrument(&self, declaration: &DeclaredInstrument) {
        {
            let mut declarations = self.declarations.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = declarations.get(declaration.name()) {
                if existing != declaration {
                    self.warn_declaration_conflict(declaration.name());
                }
                return;
            }
            declarations.insert(declaration.name().to_string(), declaration.clone());
        }

        if declaration.kind() == ConfigInstrumentKind::Histogram
            && let Some(buckets) = declaration.buckets()
        {
            // The existing declaration path owns the seal and conflict rules;
            // the start-time view snapshot reads from it.
            self.declare_histogram(declaration.name(), buckets);
        }

        // An instrument created before the declaration fixes its unit; warn
        // once at declaration time so the loss is not silent until a record.
        // Best-effort under a race: the record path reads `declared_unit` from
        // this same map, so a record that starts after the insert above takes
        // the declared unit while this check still sees the fresh cache entry
        // and warns spuriously. Checking before the insert would only trade
        // that spurious warning for a silent miss, so the order stands; the
        // configure-time wiring (declarations before routes, routes before
        // start) keeps declaration and first record apart in practice. The
        // instrument is never rebuilt.
        let normalized = normalize_otel_name(declaration.name());
        let exists = match declaration.kind() {
            ConfigInstrumentKind::Counter => self.dyn_counters.contains_key(&normalized),
            ConfigInstrumentKind::Histogram => self.dyn_histograms.contains_key(&normalized),
        };
        if exists {
            self.warn_unit_not_applied(declaration);
        }
    }

    /// Records configured boundaries for a dynamic histogram. A declaration
    /// that races the provider build loses: the seal happens before the
    /// snapshot.
    fn declare_histogram(&self, name: &str, buckets: &[f64]) {
        let normalized = normalize_otel_name(name);

        // One lock covers the seal, the read and the insert, so the set the
        // provider snapshots is exactly the set of declarations it sees.
        let mut state = self
            .declared_buckets
            .lock()
            .unwrap_or_else(|e| e.into_inner());

        if state.sealed {
            // The provider is built (or its configuration is settled): only
            // the declarations already in the snapshot were applied.
            let identical = state
                .by_name
                .get(&normalized)
                .is_some_and(|existing| existing.as_ref() == buckets);
            if !identical {
                self.warn_buckets_not_applied(name, &normalized);
            }
            return;
        }

        let stored = state.by_name.get(&normalized).map(Arc::clone);
        if let Some(existing) = stored {
            // First declaration wins; an identical re-declaration stays silent.
            if existing.as_ref() != buckets {
                self.warn_bucket_conflict(name, &normalized);
            }
            return;
        }

        state.by_name.insert(normalized, Arc::from(buckets));
    }

    fn record_histogram(&self, name: &str, value: f64, labels: &[(&str, &str)]) {
        // Start-gate: silent no-op before OtelService::start() installs the
        // global MeterProvider. Returned BEFORE any validation/normalization
        // so pre-start calls do not allocate, warn, or cache DashMap entries.
        let Some(meter) = self.meter() else {
            return;
        };
        if value.is_nan() {
            if self.warned.insert(name.to_string()) {
                tracing::warn!(
                    name,
                    "dynamic histogram value rejected (NaN); \
                     further NaN for this name will be silent"
                );
            }
            return;
        }
        let normalized = normalize_otel_name(name);
        if normalized != name && self.warned.insert(format!("sanitize:{name}")) {
            tracing::warn!(name, %normalized, "metric name sanitized for otel");
        }
        let sorted = sort_label_pairs(labels);
        let attributes: Vec<KeyValue> = sorted
            .iter()
            .map(|(k, v)| KeyValue::new((*k).to_string(), (*v).to_string()))
            .collect();

        use dashmap::mapref::entry::Entry;
        match self.dyn_histograms.entry(normalized.clone()) {
            Entry::Occupied(o) => {
                if let Some(histogram) = o.get().as_ref() {
                    histogram.record(value, &attributes);
                }
            }
            Entry::Vacant(v) => {
                let builder = meter.f64_histogram(normalized.clone());
                // The declared unit is applied once, at creation: the SDK
                // fixes an instrument's unit when it is built.
                let histogram = match self.declared_unit(name) {
                    Some(unit) => builder.with_unit(unit).build(),
                    None => builder.build(),
                };
                histogram.record(value, &attributes);
                v.insert(Some(histogram));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_create_otel_metrics() {
        let metrics = OtelMetrics::new("test-service");
        // Instruments are created lazily after start.
        metrics.mark_started();
        let _ = metrics.instruments();
    }

    #[test]
    fn test_default_implementation() {
        let metrics = OtelMetrics::default();
        metrics.mark_started();
        let _ = metrics.instruments();
    }

    #[test]
    fn test_metrics_with_noop_provider() {
        let metrics = OtelMetrics::new("test-service");

        metrics.increment_exchanges("test-route");
        metrics.increment_exchanges("test-route");
        metrics.increment_exchanges("other-route");

        metrics.increment_errors("test-route", "timeout");
        metrics.increment_errors("test-route", "connection_failed");
        metrics.increment_errors("other-route", "timeout");

        metrics.record_exchange_duration("test-route", Duration::from_millis(50));
        metrics.record_exchange_duration("test-route", Duration::from_millis(150));
        metrics.record_exchange_duration("other-route", Duration::from_secs(1));

        metrics.set_queue_depth("test-route", 5);
        metrics.set_queue_depth("test-route", 10);
        metrics.set_queue_depth("other-route", 3);

        metrics.record_circuit_breaker_change("test-route", "closed", "open");
        metrics.record_circuit_breaker_change("test-route", "open", "half_open");
        metrics.record_circuit_breaker_change("test-route", "half_open", "closed");
    }

    #[test]
    fn test_metrics_collector_trait_object() {
        // Verify OtelMetrics can be used as a trait object
        let metrics: Arc<dyn MetricsCollector> = Arc::new(OtelMetrics::new("test-service"));

        // All methods should work without panicking
        metrics.increment_exchanges("test-route");
        metrics.increment_errors("test-route", "test-error");
        metrics.record_exchange_duration("test-route", Duration::from_millis(100));
        metrics.set_queue_depth("test-route", 5);
        metrics.record_circuit_breaker_change("test-route", "closed", "open");
    }

    #[test]
    fn test_record_exchange_duration_various_values() {
        let metrics = OtelMetrics::new("test-service");

        // Test various duration values
        metrics.record_exchange_duration("route", Duration::from_micros(100));
        metrics.record_exchange_duration("route", Duration::from_millis(1));
        metrics.record_exchange_duration("route", Duration::from_millis(100));
        metrics.record_exchange_duration("route", Duration::from_secs(1));
        metrics.record_exchange_duration("route", Duration::from_secs(10));
    }

    #[test]
    fn test_circuit_breaker_all_states() {
        let metrics = OtelMetrics::new("test-service");

        // Verify delta semantics: states are mutually exclusive.
        // After a full cycle closed→open→half_open→closed, the gauge should return to 0.
        //
        // closed→open: prev=0, to=1, delta=+1 → gauge=1
        // open→half_open: prev=1, to=2, delta=+1 → gauge=2
        // half_open→closed: prev=2, to=0, delta=-2 → gauge=0
        let route = "test-route";
        let map = metrics.cb_states.lock().unwrap_or_else(|e| e.into_inner());

        // Initial state: no entry
        assert!(!map.contains_key(route));
        drop(map);

        // closed→open: delta should be +1 (0→1)
        metrics.record_circuit_breaker_change(route, "closed", "open");
        let map = metrics.cb_states.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(*map.get(route).unwrap(), 1);
        drop(map);

        // open→half_open: delta should be +1 (1→2)
        metrics.record_circuit_breaker_change(route, "open", "half_open");
        let map = metrics.cb_states.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(*map.get(route).unwrap(), 2);
        drop(map);

        // half_open→closed: delta should be -2 (2→0)
        metrics.record_circuit_breaker_change(route, "half_open", "closed");
        let map = metrics.cb_states.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(*map.get(route).unwrap(), 0);
        drop(map);

        // Test alternate spellings
        metrics.record_circuit_breaker_change(route, "closed", "halfopen");
        let map = metrics.cb_states.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(*map.get(route).unwrap(), 2);
        drop(map);

        // Test unknown state (should not panic and should not change state)
        metrics.record_circuit_breaker_change(route, "closed", "unknown");
        let map = metrics.cb_states.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(*map.get(route).unwrap(), 2); // unchanged
    }

    #[test]
    fn test_metrics_under_contention_no_panic() {
        use std::sync::Arc;
        use std::thread;

        let metrics = Arc::new(OtelMetrics::new("test-contention"));
        let mut handles = Vec::new();

        for i in 0..4 {
            let m = Arc::clone(&metrics);
            handles.push(thread::spawn(move || {
                let route = format!("route-{i}");
                for j in 0..100 {
                    m.increment_exchanges(&route);
                    m.increment_errors(&route, "timeout");
                    m.record_exchange_duration(&route, Duration::from_millis(j));
                    m.set_queue_depth(&route, j as usize);
                    m.record_circuit_breaker_change(
                        &route,
                        if j % 2 == 0 { "closed" } else { "open" },
                        if j % 2 == 0 { "open" } else { "closed" },
                    );
                }
            }));
        }

        for h in handles {
            h.join().expect("thread should not panic under contention");
        }
    }

    #[test]
    fn test_record_counter_dynamic_basic() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        // Under a no-op provider these should not panic and should record.
        metrics.record_counter("exec_spawns_total", 1.0, &[("route", "r1")]);
        metrics.record_counter("exec_spawns_total", 1.0, &[("route", "r2")]);
        // Verify the cache was populated.
        assert!(metrics.dyn_counters.contains_key("camel.exec.spawns.total"));
    }

    #[test]
    fn test_record_counter_multi_label() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        metrics.record_counter(
            "exec_policy_denials_total",
            1.0,
            &[("reason", "denied"), ("route", "r1")],
        );
        assert!(
            metrics
                .dyn_counters
                .contains_key("camel.exec.policy.denials.total")
        );
    }

    #[test]
    fn test_record_counter_value_guards() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        metrics.record_counter("bad_total", f64::NAN, &[("route", "r1")]);
        metrics.record_counter("bad_total", -1.0, &[("route", "r1")]);
        metrics.record_counter("bad_total", 1.5, &[("route", "r1")]);
        // Rejected values must NOT create a cache entry.
        assert!(!metrics.dyn_counters.contains_key("camel.bad.total"));
    }

    #[test]
    fn test_record_histogram_dynamic_basic() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        metrics.record_histogram("exec_duration_secs", 0.15, &[("route", "r1")]);
        metrics.record_histogram("exec_duration_secs", 1.5, &[("route", "r1")]);
        assert!(
            metrics
                .dyn_histograms
                .contains_key("camel.exec.duration.secs")
        );
    }

    #[test]
    fn test_record_histogram_nan_rejected() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        metrics.record_histogram("nan_hist", f64::NAN, &[("route", "r1")]);
        assert!(!metrics.dyn_histograms.contains_key("camel.nan.hist"));
    }

    #[test]
    fn test_record_counter_trait_object_dispatch() {
        // Retain a concrete handle to verify post-call state; Arc::downcast
        // requires `Any` which MetricsCollector does not have.
        let concrete = Arc::new(OtelMetrics::new("test-service"));
        concrete.mark_started();
        let dynref: Arc<dyn MetricsCollector> = concrete.clone();
        dynref.record_counter("trait_total", 1.0, &[("route", "r1")]);
        // Proves the override dispatched (the no-op default would leave the cache empty).
        assert!(
            concrete.dyn_counters.contains_key("camel.trait.total"),
            "trait-object dispatch did not populate cache"
        );
    }

    #[test]
    fn test_dynamic_meter_cached_in_once_lock() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        // Trigger dynamic instrument creation.
        metrics.record_counter("cache_check_total", 1.0, &[("route", "r1")]);
        // Verify the meter OnceLock is populated (resolved exactly once).
        assert!(
            metrics.meter.get().is_some(),
            "meter should be cached in OnceLock after first dynamic instrument"
        );
    }

    #[test]
    fn test_record_counter_warn_dedup() {
        let metrics = OtelMetrics::new("test-service");
        metrics.mark_started();
        metrics.record_counter("dedup_total", f64::NAN, &[("route", "r1")]);
        metrics.record_counter("dedup_total", -1.0, &[("route", "r1")]);
        metrics.record_counter("dedup_total", 1.5, &[("route", "r1")]);
        assert!(
            metrics.warned.contains("dedup_total"),
            "warned set should contain the offending name"
        );
    }

    #[test]
    fn test_dynamic_metrics_concurrent_no_panic() {
        use std::thread;
        let metrics = Arc::new(OtelMetrics::new("test-contention"));
        metrics.mark_started();
        let mut handles = Vec::new();
        for i in 0..4 {
            let m = Arc::clone(&metrics);
            handles.push(thread::spawn(move || {
                let route = format!("route-{i}");
                for _ in 0..100 {
                    m.record_counter("concurrent_total", 1.0, &[("route", &route)]);
                    m.record_histogram("concurrent_hist", 0.1, &[("route", &route)]);
                }
            }));
        }
        for h in handles {
            h.join().expect("thread panicked under contention");
        }
        assert!(metrics.dyn_counters.contains_key("camel.concurrent.total"));
        assert!(metrics.dyn_histograms.contains_key("camel.concurrent.hist"));
    }

    // --- Start-gate tests (audit-fix-otel-lifecycle, task 1.1) ---

    #[test]
    fn pre_start_recording_does_not_cache_instruments() {
        let metrics = OtelMetrics::new("test-svc");
        // started == false by construction
        metrics.increment_exchanges("route-1");
        metrics.record_counter("camel.exec.total", 1.0, &[]);
        metrics.record_histogram("camel.dur.hist", 1.0, &[]);
        assert!(
            metrics.instruments.get().is_none(),
            "fixed-instruments OnceLock must not populate before mark_started"
        );
        assert!(
            metrics.dyn_counters.is_empty(),
            "dyn_counters must not populate before mark_started"
        );
        assert!(
            metrics.dyn_histograms.is_empty(),
            "dyn_histograms must not populate before mark_started"
        );
    }

    #[test]
    fn post_start_populates_instruments() {
        let metrics = OtelMetrics::new("test-svc");
        metrics.mark_started();
        metrics.increment_exchanges("route-1");
        assert!(
            metrics.instruments.get().is_some(),
            "fixed-instruments OnceLock must populate after mark_started"
        );
    }

    #[test]
    fn meter_returns_none_before_start() {
        let metrics = OtelMetrics::new("test-svc");
        assert!(metrics.meter().is_none());
    }

    #[test]
    fn meter_returns_some_after_start() {
        let metrics = OtelMetrics::new("test-svc");
        metrics.mark_started();
        assert!(metrics.meter().is_some());
    }
}

#[cfg(test)]
#[path = "metrics_buckets_tests.rs"]
mod buckets_tests;

#[cfg(test)]
mod helper_tests {
    use super::*;

    #[test]
    fn normalize_otel_name_prepends_camel_dot() {
        assert_eq!(
            normalize_otel_name("exec_spawns_total"),
            "camel.exec.spawns.total"
        );
    }

    #[test]
    fn normalize_otel_name_keeps_existing_camel_prefix() {
        assert_eq!(
            normalize_otel_name("camel.exchanges.total"),
            "camel.exchanges.total"
        );
    }

    #[test]
    fn normalize_otel_name_partial_camel_prefix() {
        // "camel_foo_bar" → camel.foo.bar (underscore form gets converted)
        assert_eq!(normalize_otel_name("camel_foo_bar"), "camel.foo.bar");
    }
}
