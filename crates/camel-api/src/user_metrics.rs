//! Grammar and load-time validation for the `metric` route step.
//!
//! A route declares up to two user instruments per step: a counter (`inc`) and
//! a bounded histogram (`record`). Every label is mapped into a closed value
//! set when the instrument is built, so the collector only ever sees declared
//! literals or the static `"other"` value (ADR-0032 cardinality argument).
//!
//! [`MetricInstrument::from_spec`] is the only constructor of an instrument and
//! owns every validation rule. The spec types are the deserializable grammar;
//! the instrument holds the resolved, private label maps so no public API
//! accepts a pre-built raw label vector. [`MetricProcessor`] is the runtime
//! `Service` that emits the instrument through a [`MetricsCollector`].

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use serde::Deserialize;
use thiserror::Error;
use tower::Service;

use crate::error::CamelError;
use crate::exchange::Exchange;
use crate::metrics::MetricsCollector;
use crate::value::Value;

/// The implicit label value for anything outside a label's declared set.
const OTHER_LABEL: &str = "other";

/// Upper bound on the explicit histogram bucket boundaries a `metric` step may
/// declare.
///
/// Every series carries one sample per boundary plus the `_count` and `_sum`
/// series, so the cap bounds both the per-series memory of a backend and the
/// size of one scrape. The value matches the planned config instruments
/// surface (`rc-mmyrc`).
pub const MAX_HISTOGRAM_BUCKETS: usize = 20;

/// Default counter increment: `by` omitted from the YAML means one.
fn default_by() -> u64 {
    1
}

/// The `metric` step body: an optional counter and an optional histogram.
///
/// At least one instrument must be present; the rule is enforced by
/// [`MetricInstrument::from_spec`] because JSON Schema cannot express it.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct MetricStepSpec {
    /// Counter declaration (`metric: { inc: ... }`).
    #[serde(default)]
    pub inc: Option<CounterSpec>,
    /// Histogram declaration (`metric: { record: ... }`).
    #[serde(default)]
    pub record: Option<HistogramSpec>,
}

/// A counter instrument declaration.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct CounterSpec {
    /// Metric name; must match `^[a-zA-Z_][a-zA-Z0-9_]*$`.
    pub name: String,
    /// Literal increment applied on every exchange; defaults to one.
    /// Exchange data never raises it.
    #[serde(default = "default_by")]
    pub by: u64,
    /// Labels declared for this counter, keyed by label name.
    #[serde(default)]
    pub labels: BTreeMap<String, LabelExpr>,
}

/// A histogram instrument declaration.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct HistogramSpec {
    /// Metric name; must match `^[a-zA-Z_][a-zA-Z0-9_]*$`.
    pub name: String,
    /// Explicit upper boundaries for the histogram; absent means the backend
    /// default. A declared list must be non-empty, strictly increasing, finite
    /// and greater than zero, and at most [`MAX_HISTOGRAM_BUCKETS`] long.
    #[serde(default)]
    pub buckets: Option<Vec<f64>>,
    /// Bounded observation source (header key plus a positive finite bound).
    pub value: HistogramValueSpec,
    /// Labels declared for this histogram, keyed by label name.
    #[serde(default)]
    pub labels: BTreeMap<String, LabelExpr>,
}

/// The bounded observation source of a histogram.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct HistogramValueSpec {
    /// Header key holding the observation.
    pub header: String,
    /// Upper bound; must be finite and greater than zero.
    pub max: f64,
}

/// One declared label value: a literal, a closed projection, or an open
/// expression the grammar recognises so load can name the defect.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(untagged)]
#[non_exhaustive]
pub enum LabelExpr {
    /// A constant label value. Never interpreted as an expression.
    Literal(String),
    /// A header/property value mapped through the declared value set.
    Projected(ProjectedLabel),
    /// A `simple` template, which can resolve to any string; rejected at load
    /// with [`MetricStepError::LabelNotClosed`].
    Open(OpenLabel),
}

/// A projection reading exactly one source and mapping it into `values`.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct ProjectedLabel {
    /// Header key read with exact-key lookup.
    #[serde(default)]
    pub header: Option<String>,
    /// Exchange property key read with exact-key lookup.
    #[serde(default)]
    pub property: Option<String>,
    /// Declared value set; must be non-empty, distinct, and must not contain
    /// `other` (the `other` value is implicit). Omitted means the named
    /// `EmptyValueSet` load error.
    #[serde(default)]
    pub values: Vec<String>,
}

/// An open `simple` label expression, rejected at load.
#[derive(Debug, Clone, PartialEq, Deserialize, schemars::JsonSchema, ts_rs::TS)]
#[serde(deny_unknown_fields)]
pub struct OpenLabel {
    /// The expression text, echoed by [`MetricStepError::LabelNotClosed`].
    pub simple: String,
}

/// Named load-time failures of the `metric` step grammar.
///
/// Every variant names the offending instrument and, where one exists, the
/// label or value, so operators can discriminate programmatically. Carried by
/// [`crate::error::CamelError::UserMetric`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum MetricStepError {
    /// Neither `inc` nor `record` was declared.
    #[error("metric step declares no instrument: at least one of `inc` or `record` is required")]
    InstrumentMissing,
    /// A metric name does not match `^[a-zA-Z_][a-zA-Z0-9_]*$`.
    #[error("invalid metric name `{name}`: metric names must match ^[a-zA-Z_][a-zA-Z0-9_]*$")]
    InvalidName {
        /// The rejected name.
        name: String,
    },
    /// A label key is malformed, reserved (`le`, `quantile`), or `__`-prefixed.
    #[error(
        "invalid label key `{label}` on metric `{instrument}`: label keys must match \
         ^[a-zA-Z_][a-zA-Z0-9_]*$ and must not be reserved (`le`, `quantile`, `__*`)"
    )]
    InvalidLabelKey {
        /// The instrument carrying the label.
        instrument: String,
        /// The rejected label key.
        label: String,
    },
    /// A projection declared both or neither of `header` and `property`.
    #[error(
        "metric `{instrument}` label `{label}` must declare exactly one of `header` or `property`"
    )]
    AmbiguousSource {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the ambiguous source.
        label: String,
    },
    /// A projection declared an empty `values` list.
    #[error("metric `{instrument}` label `{label}` declares an empty `values` set")]
    EmptyValueSet {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the empty value set.
        label: String,
    },
    /// A projection repeated a value, or listed the implicit `other` value.
    #[error(
        "metric `{instrument}` label `{label}` declares duplicate value `{value}` \
         (the `other` value is implicit and must not be listed)"
    )]
    DuplicateValue {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the duplicate value.
        label: String,
        /// The repeated or explicitly listed value.
        value: String,
    },
    /// A projection declared an empty string value.
    #[error("metric `{instrument}` label `{label}` declares an empty value")]
    EmptyValue {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the empty value.
        label: String,
    },
    /// A label used an open `simple` expression, which cannot be proven to map
    /// into a closed value set.
    #[error(
        "metric `{instrument}` label `{label}` uses `{expression}`, which cannot be proven \
         to map into a closed value set; declare a `header`/`property` projection with a \
         `values` list"
    )]
    LabelNotClosed {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the open expression.
        label: String,
        /// The rejected expression text.
        expression: String,
    },
    /// A histogram `max` is not finite and greater than zero.
    #[error("metric `{instrument}` histogram `max` must be finite and greater than zero")]
    InvalidMax {
        /// The instrument with the invalid bound.
        instrument: String,
    },
    /// A histogram `value.header` is blank.
    #[error("metric `{instrument}` histogram `value.header` must be non-blank")]
    InvalidValueHeader {
        /// The instrument with the blank value header.
        instrument: String,
    },
    /// A histogram declared an explicitly empty `buckets` list.
    #[error(
        "metric `{instrument}` declares an empty `buckets` list; omit the field to use the \
         backend default"
    )]
    EmptyBucketList {
        /// The instrument with the empty bucket list.
        instrument: String,
    },
    /// A histogram bucket boundary is not finite and greater than zero.
    #[error(
        "metric `{instrument}` bucket {index} value `{value}` must be finite and greater than zero"
    )]
    InvalidBucket {
        /// The instrument with the invalid boundary.
        instrument: String,
        /// Position of the boundary in the declared list.
        index: usize,
        /// The rejected boundary, rendered for diagnostics.
        value: String,
    },
    /// A histogram bucket boundary does not exceed its predecessor, so the list
    /// is not strictly increasing.
    #[error(
        "metric `{instrument}` buckets must be strictly increasing; bucket {index} is not \
         greater than its predecessor"
    )]
    BucketsNotIncreasing {
        /// The instrument with the non-increasing bucket list.
        instrument: String,
        /// Position of the boundary that fails the ordering rule.
        index: usize,
    },
    /// A histogram declared more boundaries than [`MAX_HISTOGRAM_BUCKETS`].
    #[error("metric `{instrument}` declares {count} buckets; the maximum is {max}")]
    TooManyBuckets {
        /// The instrument with the oversized bucket list.
        instrument: String,
        /// Number of declared boundaries.
        count: usize,
        /// The permitted maximum ([`MAX_HISTOGRAM_BUCKETS`]).
        max: usize,
    },
}

/// Where a projected label reads its value from; exactly one key, exact match.
#[derive(Debug, Clone)]
enum LabelSource {
    /// `Message::header(key)`.
    Header(Arc<str>),
    /// `Exchange::property(key)`.
    Property(Arc<str>),
}

impl LabelSource {
    /// The scalar text at this label's exact key, or `None` when the key is
    /// absent or holds a non-scalar value.
    fn scalar<'a>(&self, exchange: &'a Exchange) -> Option<Cow<'a, str>> {
        let value = match self {
            LabelSource::Header(key) => exchange.input.header(key),
            LabelSource::Property(key) => exchange.property(key),
        }?;
        match value {
            Value::String(text) => Some(Cow::Borrowed(text.as_str())),
            Value::Number(number) => Some(Cow::Owned(number.to_string())),
            Value::Bool(flag) => Some(Cow::Owned(flag.to_string())),
            _ => None,
        }
    }
}

/// A label's load-time-resolved mapping into its closed value set.
#[derive(Debug, Clone)]
enum LabelMap {
    /// A literal label: the declared set is the single constant.
    Constant(Arc<str>),
    /// A total map: a declared value or the static `"other"`.
    Projected {
        /// The single declared source.
        source: LabelSource,
        /// The declared value set (`other` is implicit, never listed).
        declared: Arc<[String]>,
    },
}

impl LabelMap {
    /// Resolve this label for `exchange`.
    ///
    /// Returns the constant for a literal, the matching declared value for a
    /// projection, and the static [`OTHER_LABEL`] for everything else
    /// (missing key, non-scalar value, or a scalar outside the declared set).
    /// The exchange-derived text is compared, never stored or returned.
    fn resolve(&self, exchange: &Exchange) -> &str {
        match self {
            LabelMap::Constant(value) => value.as_ref(),
            LabelMap::Projected { source, declared } => {
                let Some(value) = source.scalar(exchange) else {
                    return OTHER_LABEL;
                };
                declared
                    .iter()
                    .find(|candidate| candidate.as_str() == value.as_ref())
                    .map(String::as_str)
                    .unwrap_or(OTHER_LABEL)
            }
        }
    }
}

/// A resolved counter declaration.
#[derive(Debug, Clone)]
struct CounterInstrument {
    /// Validated metric name.
    name: Arc<str>,
    /// Literal increment.
    by: u64,
    /// Resolved labels, sorted by label key.
    labels: Vec<(Arc<str>, LabelMap)>,
}

/// A resolved histogram declaration.
#[derive(Debug, Clone)]
struct HistogramInstrument {
    /// Validated metric name.
    name: Arc<str>,
    /// Header key holding the observation.
    value_header: Arc<str>,
    /// Validated upper bound.
    max: f64,
    /// Validated explicit bucket boundaries, or `None` for the backend default.
    buckets: Option<Arc<[f64]>>,
    /// Resolved labels, sorted by label key.
    labels: Vec<(Arc<str>, LabelMap)>,
    /// True once a skipped observation has been warned about (one warn per
    /// instrument lifetime).
    warned: Arc<AtomicBool>,
}

impl HistogramInstrument {
    /// The bounded observation carried by `exchange`, or `None` when the
    /// declared header is missing, non-numeric, NaN, or infinite.
    ///
    /// Finite values clamp to `[0, max]`.
    fn bounded_value(&self, exchange: &Exchange) -> Option<f64> {
        let observed = match exchange.input.header(&self.value_header)? {
            Value::Number(number) => number.as_f64()?,
            Value::String(text) => text.parse::<f64>().ok()?,
            _ => return None,
        };
        if !observed.is_finite() {
            return None;
        }
        Some(observed.clamp(0.0, self.max))
    }

    /// Warn once per instrument lifetime about a skipped observation.
    ///
    /// The fields are the instrument name and the header key only; the
    /// exchange-derived value is never logged.
    fn warn_skip(&self) {
        if !self.warned.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                instrument = %self.name,
                header = %self.value_header,
                "skipping histogram observation: exchange header is missing or not a finite number"
            );
        }
    }
}

/// A validated `metric` step: the resolved counter and histogram declarations.
///
/// Build one with [`MetricInstrument::from_spec`]; the fields stay private so
/// no code path outside this module can assemble a raw label vector. The
/// runtime processor ([`MetricProcessor`]) resolves every label through the
/// private maps stored here.
#[derive(Debug, Clone)]
pub struct MetricInstrument {
    counter: Option<CounterInstrument>,
    histogram: Option<HistogramInstrument>,
}

impl MetricInstrument {
    /// Validate `spec` and build the resolved instrument.
    ///
    /// This is the single enforcement point for the grammar: at least one
    /// instrument, metric names and label keys matching
    /// `^[a-zA-Z_][a-zA-Z0-9_]*$`, non-reserved label keys, exactly one
    /// projection source, a non-empty and duplicate-free value set without an
    /// explicit `other`, a finite histogram bound greater than zero, and a
    /// non-blank histogram value header. Open `simple` labels are rejected
    /// with [`MetricStepError::LabelNotClosed`].
    ///
    /// # Errors
    ///
    /// Returns the first [`MetricStepError`] encountered in validation order.
    pub fn from_spec(spec: MetricStepSpec) -> Result<Self, MetricStepError> {
        if spec.inc.is_none() && spec.record.is_none() {
            return Err(MetricStepError::InstrumentMissing);
        }
        let counter = spec.inc.map(build_counter).transpose()?;
        let histogram = spec.record.map(build_histogram).transpose()?;
        Ok(Self { counter, histogram })
    }

    /// Emit the declared instruments for `exchange` through `collector`.
    ///
    /// Labels are assembled only from [`LabelMap::resolve`], so the collector
    /// never sees an exchange-derived raw string. A skipped histogram
    /// observation warns at most once per instrument lifetime. Emission can
    /// never fail the route: this method returns nothing and mutates no
    /// exchange state.
    fn emit(&self, exchange: &Exchange, collector: &dyn MetricsCollector) {
        if let Some(counter) = &self.counter {
            let labels = resolved_labels(&counter.labels, exchange);
            // allow-open-label rc-hjw91 (name: operator route config; labels resolved through the instrument's closed set)
            collector.record_counter(&counter.name, counter.by as f64, &labels);
        }
        if let Some(histogram) = &self.histogram {
            match histogram.bounded_value(exchange) {
                Some(value) => {
                    let labels = resolved_labels(&histogram.labels, exchange);
                    // allow-open-label rc-hjw91 (name: operator route config; labels resolved through the instrument's closed set)
                    collector.record_histogram(&histogram.name, value, &labels);
                }
                None => histogram.warn_skip(),
            }
        }
    }
}

/// Resolve every declared label of an instrument for `exchange`.
fn resolved_labels<'a>(
    labels: &'a [(Arc<str>, LabelMap)],
    exchange: &Exchange,
) -> Vec<(&'a str, &'a str)> {
    labels
        .iter()
        .map(|(key, map)| (key.as_ref(), map.resolve(exchange)))
        .collect()
}

/// The runtime processor that emits a [`MetricInstrument`].
///
/// Cloneable and cheap: it shares the validated declarations and the
/// late-bound collector. Every label value it forwards is either a declared
/// literal or the static `"other"`, and emission is best-effort — the
/// exchange passes through unchanged and the route never fails because of a
/// metric.
#[derive(Clone)]
pub struct MetricProcessor {
    /// The validated instrument declarations.
    instrument: Arc<MetricInstrument>,
    /// The collector injected at route start.
    collector: Arc<dyn MetricsCollector>,
}

impl MetricProcessor {
    /// Build a processor that emits `instrument` through `collector`.
    ///
    /// A histogram instrument carrying an explicit bucket list declares it
    /// through [`MetricsCollector::declare_histogram`] here, once, before any
    /// observation; an absent list leaves aggregation to the backend default.
    pub fn new(instrument: MetricInstrument, collector: Arc<dyn MetricsCollector>) -> Self {
        if let Some(histogram) = &instrument.histogram
            && let Some(buckets) = histogram.buckets.as_deref()
        {
            collector.declare_histogram(&histogram.name, buckets);
        }
        Self {
            instrument: Arc::new(instrument),
            collector,
        }
    }
}

impl Service<Exchange> for MetricProcessor {
    type Response = Exchange;
    type Error = CamelError;
    type Future = Pin<Box<dyn Future<Output = Result<Exchange, CamelError>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, exchange: Exchange) -> Self::Future {
        self.instrument.emit(&exchange, self.collector.as_ref());
        Box::pin(async move { Ok(exchange) })
    }
}

/// `^[a-zA-Z_][a-zA-Z0-9_]*$` as a hand-written ASCII check (camel-api has no
/// `regex` dependency).
fn is_metric_identifier(text: &str) -> bool {
    let mut bytes = text.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_alphabetic() || first == b'_' => {}
        _ => return false,
    }
    bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Label keys reserved by the metrics backends.
fn is_reserved_label_key(key: &str) -> bool {
    key == "le" || key == "quantile" || key.starts_with("__")
}

fn build_counter(spec: CounterSpec) -> Result<CounterInstrument, MetricStepError> {
    if !is_metric_identifier(&spec.name) {
        return Err(MetricStepError::InvalidName { name: spec.name });
    }
    let labels = build_labels(&spec.name, spec.labels)?;
    Ok(CounterInstrument {
        name: Arc::from(spec.name),
        by: spec.by,
        labels,
    })
}

fn build_histogram(spec: HistogramSpec) -> Result<HistogramInstrument, MetricStepError> {
    if !is_metric_identifier(&spec.name) {
        return Err(MetricStepError::InvalidName { name: spec.name });
    }
    let labels = build_labels(&spec.name, spec.labels)?;
    if !spec.value.max.is_finite() || spec.value.max <= 0.0 {
        return Err(MetricStepError::InvalidMax {
            instrument: spec.name,
        });
    }
    if spec.value.header.trim().is_empty() {
        return Err(MetricStepError::InvalidValueHeader {
            instrument: spec.name,
        });
    }
    let buckets = build_buckets(&spec.name, spec.buckets)?;
    Ok(HistogramInstrument {
        name: Arc::from(spec.name),
        value_header: Arc::from(spec.value.header),
        max: spec.value.max,
        buckets,
        labels,
        warned: Arc::new(AtomicBool::new(false)),
    })
}

/// Validate the declared histogram bucket boundaries.
///
/// `None` means the backend default and builds nothing. A declared list must be
/// non-empty, at most [`MAX_HISTOGRAM_BUCKETS`] long, finite, greater than
/// zero, and strictly increasing, in that validation order.
fn build_buckets(
    instrument: &str,
    buckets: Option<Vec<f64>>,
) -> Result<Option<Arc<[f64]>>, MetricStepError> {
    let Some(list) = buckets else {
        return Ok(None);
    };
    if list.is_empty() {
        return Err(MetricStepError::EmptyBucketList {
            instrument: instrument.to_string(),
        });
    }
    if list.len() > MAX_HISTOGRAM_BUCKETS {
        return Err(MetricStepError::TooManyBuckets {
            instrument: instrument.to_string(),
            count: list.len(),
            max: MAX_HISTOGRAM_BUCKETS,
        });
    }
    for (index, value) in list.iter().copied().enumerate() {
        if !value.is_finite() || value <= 0.0 {
            return Err(MetricStepError::InvalidBucket {
                instrument: instrument.to_string(),
                index,
                value: value.to_string(),
            });
        }
        if index > 0 && value <= list[index - 1] {
            return Err(MetricStepError::BucketsNotIncreasing {
                instrument: instrument.to_string(),
                index,
            });
        }
    }
    Ok(Some(Arc::from(list)))
}

fn build_labels(
    instrument: &str,
    labels: BTreeMap<String, LabelExpr>,
) -> Result<Vec<(Arc<str>, LabelMap)>, MetricStepError> {
    let mut resolved = Vec::with_capacity(labels.len());
    for (key, expression) in labels {
        if !is_metric_identifier(&key) || is_reserved_label_key(&key) {
            return Err(MetricStepError::InvalidLabelKey {
                instrument: instrument.to_string(),
                label: key,
            });
        }
        let map = build_label(instrument, &key, expression)?;
        resolved.push((Arc::from(key), map));
    }
    Ok(resolved)
}

fn build_label(
    instrument: &str,
    label: &str,
    expression: LabelExpr,
) -> Result<LabelMap, MetricStepError> {
    match expression {
        LabelExpr::Literal(value) => {
            if value.is_empty() {
                return Err(MetricStepError::EmptyValue {
                    instrument: instrument.to_string(),
                    label: label.to_string(),
                });
            }
            Ok(LabelMap::Constant(Arc::from(value)))
        }
        LabelExpr::Projected(projection) => build_projection(instrument, label, projection),
        LabelExpr::Open(open) => Err(MetricStepError::LabelNotClosed {
            instrument: instrument.to_string(),
            label: label.to_string(),
            expression: open.simple,
        }),
    }
}

fn build_projection(
    instrument: &str,
    label: &str,
    projection: ProjectedLabel,
) -> Result<LabelMap, MetricStepError> {
    let source = match (projection.header, projection.property) {
        (Some(header), None) => LabelSource::Header(Arc::from(header)),
        (None, Some(property)) => LabelSource::Property(Arc::from(property)),
        _ => {
            return Err(MetricStepError::AmbiguousSource {
                instrument: instrument.to_string(),
                label: label.to_string(),
            });
        }
    };
    if projection.values.is_empty() {
        return Err(MetricStepError::EmptyValueSet {
            instrument: instrument.to_string(),
            label: label.to_string(),
        });
    }
    for (index, value) in projection.values.iter().enumerate() {
        if value.is_empty() {
            return Err(MetricStepError::EmptyValue {
                instrument: instrument.to_string(),
                label: label.to_string(),
            });
        }
        // `other` is implicit; listing it would emit a value outside the
        // declared set.
        if value == "other" || projection.values[..index].contains(value) {
            return Err(MetricStepError::DuplicateValue {
                instrument: instrument.to_string(),
                label: label.to_string(),
                value: value.clone(),
            });
        }
    }
    Ok(LabelMap::Projected {
        source,
        declared: Arc::from(projection.values),
    })
}

#[cfg(test)]
#[path = "user_metrics_tests.rs"]
mod tests;
