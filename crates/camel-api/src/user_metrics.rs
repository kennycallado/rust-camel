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

use crate::config_instruments::{ConfigInstrumentKind, DeclaredInstrument};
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
    /// Declared label values.
    ///
    /// `Some(list)` is an inline declaration: the list must be non-empty,
    /// distinct, and must not contain `other` (the `other` value is implicit);
    /// an explicit empty list is the named `EmptyValueSet` load error. `None`
    /// inherits the value set of the context declaration for the instrument
    /// name and is resolved at route load.
    #[serde(default)]
    pub values: Option<Vec<String>>,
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
    /// A step reference names an instrument no context declaration provides.
    #[error(
        "metric step references instrument `{instrument}`, which is not declared; declare it under \
         `[observability.metrics] instruments` or give each label an explicit `values` set"
    )]
    InstrumentNotDeclared {
        /// The referenced instrument name.
        instrument: String,
    },
    /// A step re-declares a context-declared instrument: it restates its own
    /// value sets or histogram boundaries inline, or it uses a `camel_`-prefixed
    /// name that normalizes onto the declared instrument.
    #[error(
        "metric step re-declares instrument `{instrument}`; reference the declared name without \
         its own `values`/`buckets`, or rename this instrument"
    )]
    InstrumentRedeclared {
        /// The referenced instrument name.
        instrument: String,
    },
    /// A step uses a kind the context declaration gives the instrument.
    #[error(
        "metric step declares instrument `{instrument}` as a {step}, but the context declares it \
         as a {declared}; declare one kind under `[observability.metrics] instruments`"
    )]
    RedeclarationKindMismatch {
        /// The referenced instrument name.
        instrument: String,
        /// The kind the context declaration gives the instrument.
        declared: String,
        /// The kind the step uses for the instrument.
        step: String,
    },
    /// A declared label has no binding in the referencing step.
    #[error(
        "metric step references instrument `{instrument}` without binding the declared label \
         `{label}`; bind every declared label or give each label an explicit `values` set"
    )]
    MissingLabel {
        /// The referenced instrument name.
        instrument: String,
        /// The declared label the step does not bind.
        label: String,
    },
    /// A step binds a label the context declaration does not name.
    #[error(
        "metric step binds label `{label}` on instrument `{instrument}`, which the declaration \
         does not name; declare it under `[observability.metrics] instruments` or give each label \
         an explicit `values` set"
    )]
    UndeclaredLabel {
        /// The referenced instrument name.
        instrument: String,
        /// The step label the declaration does not name.
        label: String,
    },
    /// A literal label value is outside the declared value set.
    #[error(
        "metric step sets label `{label}` of instrument `{instrument}` to `{value}`, which is not \
         in the declared value set; add the value to the declaration or give the label an \
         explicit `values` set"
    )]
    ValueNotInDeclaredSet {
        /// The referenced instrument name.
        instrument: String,
        /// The label carrying the rejected value.
        label: String,
        /// The literal outside the declared set.
        value: String,
    },
    /// A reference step was compiled without a route id, so the automatic
    /// `route` label cannot be appended.
    #[error(
        "metric step references instrument `{instrument}` but no route id is available for the \
         automatic `route` label; compile the step as part of a route"
    )]
    RouteLabelMissing {
        /// The referenced instrument name.
        instrument: String,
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
    /// A projection waiting for the context declaration of its instrument; the
    /// value set arrives at route load, where it becomes [`LabelMap::Projected`].
    PendingProjection {
        /// The single declared source.
        source: LabelSource,
    },
}

impl LabelMap {
    /// Resolve this label for `exchange`.
    ///
    /// Returns the constant for a literal, the matching declared value for a
    /// projection, and the static [`OTHER_LABEL`] for everything else
    /// (missing key, non-scalar value, or a scalar outside the declared set).
    /// The exchange-derived text is compared, never stored or returned.
    ///
    /// A [`LabelMap::PendingProjection`] never reaches runtime emission: route
    /// load resolves it into a projection or rejects the route, so the
    /// `OTHER_LABEL` arm is an unreachable guard.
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
            LabelMap::PendingProjection { .. } => OTHER_LABEL,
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
    /// Route id of the automatic `route` label; set only when the step
    /// references a context declaration. The `route` label is appended after
    /// the sorted declared labels, so the emitted vector is not globally
    /// sorted: backends must key labels by name, not by position.
    route: Option<Arc<str>>,
}

impl CounterInstrument {
    /// The validated metric name.
    fn name(&self) -> &str {
        &self.name
    }

    /// The instrument kind this sub-instrument expresses.
    fn kind(&self) -> ConfigInstrumentKind {
        ConfigInstrumentKind::Counter
    }

    /// True when any label still waits for the context declaration.
    fn has_pending(&self) -> bool {
        labels_have_pending(&self.labels)
    }

    /// Resolve this counter against its context `declaration`.
    ///
    /// # Errors
    ///
    /// Returns the first [`MetricStepError`] the declaration comparison finds;
    /// see [`resolve_labels_against`] for the label order and
    /// [`MetricStepError::RouteLabelMissing`] for the route guard.
    fn resolve(
        &mut self,
        declaration: &DeclaredInstrument,
        route_id: Option<&str>,
    ) -> Result<(), MetricStepError> {
        resolve_labels_against(
            &self.name,
            self.kind(),
            &mut self.labels,
            false,
            declaration,
        )?;
        let Some(route_id) = route_id else {
            return Err(MetricStepError::RouteLabelMissing {
                instrument: self.name.to_string(),
            });
        };
        self.route = Some(Arc::from(route_id));
        Ok(())
    }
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
    /// Route id of the automatic `route` label; set only when the step
    /// references a context declaration. The `route` label is appended after
    /// the sorted declared labels, so the emitted vector is not globally
    /// sorted: backends must key labels by name, not by position.
    route: Option<Arc<str>>,
    /// True once a skipped observation has been warned about (one warn per
    /// instrument lifetime).
    warned: Arc<AtomicBool>,
}

impl HistogramInstrument {
    /// The validated metric name.
    fn name(&self) -> &str {
        &self.name
    }

    /// The instrument kind this sub-instrument expresses.
    fn kind(&self) -> ConfigInstrumentKind {
        ConfigInstrumentKind::Histogram
    }

    /// True when any label still waits for the context declaration.
    fn has_pending(&self) -> bool {
        labels_have_pending(&self.labels)
    }

    /// Resolve this histogram against its context `declaration`.
    ///
    /// The step keeps its own bounded observation source (`value`/`max`) and
    /// takes no boundaries of its own: an explicit `buckets` list is
    /// [`MetricStepError::InstrumentRedeclared`], because the declaration
    /// already registered the boundaries.
    ///
    /// # Errors
    ///
    /// Returns the first [`MetricStepError`] the declaration comparison finds;
    /// see [`resolve_labels_against`] for the label order and
    /// [`MetricStepError::RouteLabelMissing`] for the route guard.
    fn resolve(
        &mut self,
        declaration: &DeclaredInstrument,
        route_id: Option<&str>,
    ) -> Result<(), MetricStepError> {
        resolve_labels_against(
            &self.name,
            self.kind(),
            &mut self.labels,
            self.buckets.is_some(),
            declaration,
        )?;
        let Some(route_id) = route_id else {
            return Err(MetricStepError::RouteLabelMissing {
                instrument: self.name.to_string(),
            });
        };
        self.route = Some(Arc::from(route_id));
        Ok(())
    }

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
            let mut labels = resolved_labels(&counter.labels, exchange);
            if let Some(route) = counter.route.as_deref() {
                labels.push(("route", route));
            }
            // allow-open-label rc-hjw91 (name: operator route config; labels resolved through the instrument's closed set)
            collector.record_counter(&counter.name, counter.by as f64, &labels);
        }
        if let Some(histogram) = &self.histogram {
            match histogram.bounded_value(exchange) {
                Some(value) => {
                    let mut labels = resolved_labels(&histogram.labels, exchange);
                    if let Some(route) = histogram.route.as_deref() {
                        labels.push(("route", route));
                    }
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

/// True when any label still waits for its context declaration.
fn labels_have_pending(labels: &[(Arc<str>, LabelMap)]) -> bool {
    labels
        .iter()
        .any(|(_, map)| matches!(map, LabelMap::PendingProjection { .. }))
}

/// Reject an inline name that normalizes onto a declared instrument name.
///
/// OTel normalizes `camel_app_orders` to `camel.app.orders`, the same
/// instrument identity as a declared `app_orders`: the inline step would record
/// first, lose the declared unit, and mix the two label sets. Prometheus keeps
/// the two in different families, but one shared identity is enough to reject
/// the step.
fn reject_camel_prefixed_shadow(
    name: &str,
    collector: &dyn MetricsCollector,
) -> Result<(), MetricStepError> {
    let Some(stripped) = name.strip_prefix("camel_") else {
        return Ok(());
    };
    if collector.declared_instrument(stripped).is_some() {
        return Err(MetricStepError::InstrumentRedeclared {
            instrument: name.to_string(),
        });
    }
    Ok(())
}

/// Resolve a sub-instrument's labels against its context `declaration`.
///
/// The order is fixed: kind, then inline redeclaration, then the label-name
/// binding (missing before extra), then the values. `explicit_buckets` carries
/// the histogram's own `buckets` redeclaration, which a counter cannot express.
fn resolve_labels_against(
    name: &str,
    kind: ConfigInstrumentKind,
    labels: &mut [(Arc<str>, LabelMap)],
    explicit_buckets: bool,
    declaration: &DeclaredInstrument,
) -> Result<(), MetricStepError> {
    if declaration.kind() != kind {
        return Err(MetricStepError::RedeclarationKindMismatch {
            instrument: name.to_string(),
            declared: declaration.kind().as_str().to_string(),
            step: kind.as_str().to_string(),
        });
    }
    if explicit_buckets
        || labels
            .iter()
            .any(|(_, map)| matches!(map, LabelMap::Projected { .. }))
    {
        return Err(MetricStepError::InstrumentRedeclared {
            instrument: name.to_string(),
        });
    }
    for (declared_label, _) in declaration.labels() {
        if !labels.iter().any(|(key, _)| key.as_ref() == declared_label) {
            return Err(MetricStepError::MissingLabel {
                instrument: name.to_string(),
                label: declared_label.to_string(),
            });
        }
    }
    for (key, _) in labels.iter() {
        if declaration.label_values(key).is_none() {
            return Err(MetricStepError::UndeclaredLabel {
                instrument: name.to_string(),
                label: key.to_string(),
            });
        }
    }
    for (key, map) in labels.iter_mut() {
        match map {
            LabelMap::Constant(value) => {
                let declared = declaration.label_values(key).unwrap_or_default();
                if !declared.iter().any(|candidate| candidate == value.as_ref()) {
                    return Err(MetricStepError::ValueNotInDeclaredSet {
                        instrument: name.to_string(),
                        label: key.to_string(),
                        value: value.to_string(),
                    });
                }
            }
            LabelMap::PendingProjection { source } => {
                // Defensive guard: the loop above already rejected every label
                // the declaration does not name, so this arm is unreachable. It
                // stays so the mapping into the declared set is total rather
                // than panicking.
                let Some(declared) = declaration.label_values(key) else {
                    return Err(MetricStepError::UndeclaredLabel {
                        instrument: name.to_string(),
                        label: key.to_string(),
                    });
                };
                *map = LabelMap::Projected {
                    source: source.clone(),
                    declared: Arc::from(declared),
                };
            }
            LabelMap::Projected { .. } => {}
        }
    }
    Ok(())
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
    /// Each present sub-instrument (a step may carry both `inc` and `record`)
    /// is resolved independently: when the collector answers
    /// [`MetricsCollector::declared_instrument`] for its name, the step is a
    /// reference and is resolved against that context declaration, with the
    /// automatic `route` label appended from `route_id`; the declared
    /// boundaries are already registered, so nothing is declared again. When no
    /// declaration exists, a sub-instrument with a pending projection fails
    /// with [`MetricStepError::InstrumentNotDeclared`]; an inline
    /// sub-instrument keeps its own path and an inline histogram with an
    /// explicit bucket list declares it here, once, before any observation. An
    /// inline name of `camel_` plus a declared name is
    /// [`MetricStepError::InstrumentRedeclared`]: OTel normalizes both onto the
    /// same instrument, so the inline step cannot shadow a declaration.
    ///
    /// # Errors
    ///
    /// Returns the first [`MetricStepError`] of the reference resolution.
    pub fn new(
        mut instrument: MetricInstrument,
        collector: Arc<dyn MetricsCollector>,
        route_id: Option<&str>,
    ) -> Result<Self, MetricStepError> {
        if let Some(counter) = instrument.counter.as_mut() {
            match collector.declared_instrument(counter.name()) {
                Some(declaration) => counter.resolve(&declaration, route_id)?,
                None => {
                    if counter.has_pending() {
                        return Err(MetricStepError::InstrumentNotDeclared {
                            instrument: counter.name().to_string(),
                        });
                    }
                    reject_camel_prefixed_shadow(counter.name(), collector.as_ref())?;
                }
            }
        }
        if let Some(histogram) = instrument.histogram.as_mut() {
            match collector.declared_instrument(histogram.name()) {
                Some(declaration) => histogram.resolve(&declaration, route_id)?,
                None => {
                    if histogram.has_pending() {
                        return Err(MetricStepError::InstrumentNotDeclared {
                            instrument: histogram.name().to_string(),
                        });
                    }
                    reject_camel_prefixed_shadow(histogram.name(), collector.as_ref())?;
                    if let Some(buckets) = histogram.buckets.as_deref() {
                        collector.declare_histogram(histogram.name(), buckets);
                    }
                }
            }
        }
        Ok(Self {
            instrument: Arc::new(instrument),
            collector,
        })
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

/// A neutral defect of a declared histogram bucket list.
///
/// [`validate_bucket_list`] returns this so the `metric` step grammar and the
/// context declaration grammar share one bucket rule and map the same defect to
/// their own namespaced error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BucketDefect {
    /// The list is explicitly empty.
    Empty,
    /// The list carries more boundaries than [`MAX_HISTOGRAM_BUCKETS`].
    TooMany {
        /// Number of declared boundaries.
        count: usize,
    },
    /// A boundary is not finite and greater than zero.
    Invalid {
        /// Position of the boundary in the declared list.
        index: usize,
        /// The rejected boundary, rendered for diagnostics.
        value: String,
    },
    /// A boundary does not exceed its predecessor, so the list is not strictly
    /// increasing.
    NotIncreasing {
        /// Position of the boundary that fails the ordering rule.
        index: usize,
    },
}

/// Validate a declared histogram bucket list.
///
/// The list must be non-empty, at most [`MAX_HISTOGRAM_BUCKETS`] long, every
/// boundary finite and greater than zero, and the list strictly increasing, in
/// that order. Callers map the returned defect to their own error type.
pub(crate) fn validate_bucket_list(list: &[f64]) -> Result<(), BucketDefect> {
    if list.is_empty() {
        return Err(BucketDefect::Empty);
    }
    if list.len() > MAX_HISTOGRAM_BUCKETS {
        return Err(BucketDefect::TooMany { count: list.len() });
    }
    for (index, value) in list.iter().copied().enumerate() {
        if !value.is_finite() || value <= 0.0 {
            return Err(BucketDefect::Invalid {
                index,
                value: value.to_string(),
            });
        }
        if index > 0 && value <= list[index - 1] {
            return Err(BucketDefect::NotIncreasing { index });
        }
    }
    Ok(())
}

/// A neutral defect of a declared label key.
///
/// [`validate_label_key`] returns this so the `metric` step grammar and the
/// context declaration grammar share the identifier grammar and the backend
/// reserved keys (`le`, `quantile`, `__*`). The context grammar adds `route`
/// itself because the automatic route label is a context-level rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LabelKeyDefect {
    /// The key does not match `^[a-zA-Z_][a-zA-Z0-9_]*$`.
    Invalid,
    /// The key is reserved by the metrics backends (`le`, `quantile`, `__*`).
    Reserved,
}

/// Validate a declared label key against the metric identifier grammar and the
/// backend reserved keys.
pub(crate) fn validate_label_key(key: &str) -> Result<(), LabelKeyDefect> {
    if !is_metric_identifier(key) {
        return Err(LabelKeyDefect::Invalid);
    }
    if is_reserved_label_key(key) {
        return Err(LabelKeyDefect::Reserved);
    }
    Ok(())
}

/// A neutral defect of a declared label value set.
///
/// [`validate_value_set`] returns this so the `metric` step grammar and the
/// context declaration grammar share one closed-set rule. The implicit `other`
/// value is treated as a duplicate: it must never be listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueSetDefect {
    /// The value set is empty.
    EmptySet,
    /// A value is the empty string.
    EmptyValue,
    /// A value repeats an earlier value or explicitly lists `other`.
    DuplicateValue(String),
}

/// Validate a declared label value set.
///
/// The set must be non-empty, contain no empty value, and contain no duplicate
/// value; the implicit `other` value is never listable.
pub(crate) fn validate_value_set(values: &[String]) -> Result<(), ValueSetDefect> {
    if values.is_empty() {
        return Err(ValueSetDefect::EmptySet);
    }
    for (index, value) in values.iter().enumerate() {
        if value.is_empty() {
            return Err(ValueSetDefect::EmptyValue);
        }
        if value == OTHER_LABEL || values[..index].contains(value) {
            return Err(ValueSetDefect::DuplicateValue(value.clone()));
        }
    }
    Ok(())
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
        route: None,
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
        route: None,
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
    match validate_bucket_list(&list) {
        Ok(()) => {}
        Err(BucketDefect::Empty) => {
            return Err(MetricStepError::EmptyBucketList {
                instrument: instrument.to_string(),
            });
        }
        Err(BucketDefect::TooMany { count }) => {
            return Err(MetricStepError::TooManyBuckets {
                instrument: instrument.to_string(),
                count,
                max: MAX_HISTOGRAM_BUCKETS,
            });
        }
        Err(BucketDefect::Invalid { index, value }) => {
            return Err(MetricStepError::InvalidBucket {
                instrument: instrument.to_string(),
                index,
                value,
            });
        }
        Err(BucketDefect::NotIncreasing { index }) => {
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
        if validate_label_key(&key).is_err() {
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
    let Some(values) = projection.values else {
        return Ok(LabelMap::PendingProjection { source });
    };
    match validate_value_set(&values) {
        Ok(()) => {}
        Err(ValueSetDefect::EmptySet) => {
            return Err(MetricStepError::EmptyValueSet {
                instrument: instrument.to_string(),
                label: label.to_string(),
            });
        }
        Err(ValueSetDefect::EmptyValue) => {
            return Err(MetricStepError::EmptyValue {
                instrument: instrument.to_string(),
                label: label.to_string(),
            });
        }
        Err(ValueSetDefect::DuplicateValue(value)) => {
            return Err(MetricStepError::DuplicateValue {
                instrument: instrument.to_string(),
                label: label.to_string(),
                value,
            });
        }
    }
    Ok(LabelMap::Projected {
        source,
        declared: Arc::from(values),
    })
}

#[cfg(test)]
#[path = "user_metrics_tests.rs"]
mod tests;
