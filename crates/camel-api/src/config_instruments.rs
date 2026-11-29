//! Grammar and load-time validation for context-declared metric instruments.
//!
//! The context configuration (`observability.metrics.instruments`) declares the
//! user instruments a context owns: name, kind, unit, label value sets, and
//! histogram boundaries. [`ConfigInstrumentSpec`] is the deserializable grammar;
//! [`DeclaredInstrument::from_specs`] is the only constructor of the resolved
//! model, and [`DeclaredInstrument`] keeps its fields private so no later code
//! can mutate a declared value set.
//!
//! Every rule is closed: a gauge is not expressible, the name must live in the
//! `app_` namespace without a generated suffix, label sets are capped and
//! enumerated, and histogram boundaries follow the same rule as the `metric`
//! step. A rejected declaration is a named [`ConfigInstrumentError`], so the
//! configuration load fails before any context exists or any partial
//! declaration reaches a collector.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::Deserialize;
use thiserror::Error;

use crate::user_metrics::{
    BucketDefect, LabelKeyDefect, MAX_HISTOGRAM_BUCKETS, ValueSetDefect, validate_bucket_list,
    validate_label_key, validate_value_set,
};

/// Maximum number of declared labels on one instrument.
///
/// The automatic `route` label is added by the runtime and is not counted.
pub const MAX_CONFIG_LABELS: usize = 5;

/// Maximum number of declared values on one label.
pub const MAX_CONFIG_LABEL_VALUES: usize = 32;

/// One context-declared metric instrument, as written in the configuration.
///
/// This is the raw grammar. Validation and resolution happen in
/// [`DeclaredInstrument::from_specs`]; the spec stays unresolved in the levers
/// configuration and carries no policy of its own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigInstrumentSpec {
    /// Instrument name; must match `^app_[a-z][a-z0-9_]{0,58}$` and must not
    /// carry a generated `_total`/`_seconds`/`_bytes` suffix.
    pub name: String,
    /// Instrument kind; a gauge is not expressible.
    pub kind: ConfigInstrumentKind,
    /// Instrument unit from the closed set `seconds`, `bytes`, `1`.
    pub unit: MetricUnit,
    /// Declared labels and their closed value sets.
    #[serde(default)]
    pub labels: Vec<ConfigLabelSpec>,
    /// Explicit histogram boundaries; absent means the backend default. Only a
    /// histogram may declare them.
    #[serde(default)]
    pub buckets: Option<Vec<f64>>,
}

/// The closed instrument kind of a context declaration.
///
/// exhaustive-by-contract: kind is the closed counter|histogram contract; gauges are rejected by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigInstrumentKind {
    /// A counter, emitted as `camel_<name>_<unit-suffix>_total` by Prometheus.
    Counter,
    /// A histogram, emitted as `camel_<name>_<unit-suffix>` by Prometheus.
    Histogram,
}

impl ConfigInstrumentKind {
    /// The configuration spelling of this kind (`"counter"` or `"histogram"`).
    pub fn as_str(self) -> &'static str {
        match self {
            ConfigInstrumentKind::Counter => "counter",
            ConfigInstrumentKind::Histogram => "histogram",
        }
    }
}

/// The closed instrument unit of a context declaration.
///
/// exhaustive-by-contract: unit is the closed seconds|bytes|1 contract; any other unit is rejected by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum MetricUnit {
    /// Duration in seconds; Prometheus suffix `_seconds`, OTel unit `s`.
    #[serde(rename = "seconds")]
    Seconds,
    /// Size in bytes; Prometheus suffix `_bytes`, OTel unit `By`.
    #[serde(rename = "bytes")]
    Bytes,
    /// Dimensionless; no Prometheus suffix, OTel unit `1`.
    #[serde(rename = "1")]
    One,
}

impl MetricUnit {
    /// The name suffix Prometheus appends for this unit (`""` for `1`).
    pub fn prometheus_suffix(self) -> &'static str {
        match self {
            MetricUnit::Seconds => "_seconds",
            MetricUnit::Bytes => "_bytes",
            MetricUnit::One => "",
        }
    }

    /// The OpenTelemetry unit metadata for this unit.
    pub fn otel_unit(self) -> &'static str {
        match self {
            MetricUnit::Seconds => "s",
            MetricUnit::Bytes => "By",
            MetricUnit::One => "1",
        }
    }
}

/// One declared label of a context instrument.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigLabelSpec {
    /// Label name; must match the metric identifier grammar and must not be
    /// reserved (`route`, `le`, `quantile`, `__*`).
    pub name: String,
    /// Closed value set for this label: non-empty, distinct, and without the
    /// implicit `other` value.
    pub values: Vec<String>,
}

/// A validated, immutable context instrument declaration.
///
/// Build one with [`DeclaredInstrument::from_specs`]. The fields stay private so
/// no code path outside this module can replace a declared value set after
/// validation.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredInstrument {
    /// Validated instrument name.
    name: Arc<str>,
    /// Validated instrument kind.
    kind: ConfigInstrumentKind,
    /// Validated instrument unit.
    unit: MetricUnit,
    /// Declared labels, sorted by label name, each with its closed value set.
    labels: BTreeMap<String, Arc<[String]>>,
    /// Validated histogram boundaries, or `None` for the backend default.
    buckets: Option<Arc<[f64]>>,
}

impl DeclaredInstrument {
    /// Validate `specs` and build the resolved declarations.
    ///
    /// This is the single enforcement point for the context declaration
    /// grammar. Validation order per entry is: name grammar, generated suffix,
    /// duplicate name, duplicate label name, label count cap, then per label
    /// the key grammar/reserved names, the value count cap and the value-set
    /// rule, then the histogram bucket rule.
    ///
    /// # Errors
    ///
    /// Returns the first [`ConfigInstrumentError`] encountered in validation
    /// order.
    pub fn from_specs(
        specs: Vec<ConfigInstrumentSpec>,
    ) -> Result<Vec<DeclaredInstrument>, ConfigInstrumentError> {
        let mut declared = Vec::with_capacity(specs.len());
        for spec in specs {
            if !is_config_instrument_name(&spec.name) {
                return Err(ConfigInstrumentError::InvalidName { name: spec.name });
            }
            if let Some(suffix) = generated_name_suffix(&spec.name) {
                return Err(ConfigInstrumentError::GeneratedNameSuffix {
                    name: spec.name,
                    suffix: suffix.to_string(),
                });
            }
            if declared
                .iter()
                .any(|existing: &DeclaredInstrument| existing.name() == spec.name)
            {
                return Err(ConfigInstrumentError::DuplicateName { name: spec.name });
            }
            let mut seen = BTreeSet::new();
            for label in &spec.labels {
                if !seen.insert(label.name.as_str()) {
                    return Err(ConfigInstrumentError::DuplicateLabelName {
                        instrument: spec.name,
                        label: label.name.clone(),
                    });
                }
            }
            if spec.labels.len() > MAX_CONFIG_LABELS {
                return Err(ConfigInstrumentError::TooManyLabels {
                    instrument: spec.name,
                    count: spec.labels.len(),
                    max: MAX_CONFIG_LABELS,
                });
            }
            let instrument = spec.name.clone();
            let mut labels = BTreeMap::new();
            for label in spec.labels {
                match validate_label_key(&label.name) {
                    Ok(()) if label.name == "route" => {
                        return Err(ConfigInstrumentError::ReservedLabelName {
                            instrument,
                            label: label.name,
                        });
                    }
                    Ok(()) => {}
                    Err(LabelKeyDefect::Invalid) => {
                        return Err(ConfigInstrumentError::InvalidLabelName {
                            instrument,
                            label: label.name,
                        });
                    }
                    Err(LabelKeyDefect::Reserved) => {
                        return Err(ConfigInstrumentError::ReservedLabelName {
                            instrument,
                            label: label.name,
                        });
                    }
                }
                if label.values.len() > MAX_CONFIG_LABEL_VALUES {
                    return Err(ConfigInstrumentError::TooManyValues {
                        instrument,
                        label: label.name,
                        count: label.values.len(),
                        max: MAX_CONFIG_LABEL_VALUES,
                    });
                }
                match validate_value_set(&label.values) {
                    Ok(()) => {}
                    Err(ValueSetDefect::EmptySet) => {
                        return Err(ConfigInstrumentError::EmptyValueSet {
                            instrument,
                            label: label.name,
                        });
                    }
                    Err(ValueSetDefect::EmptyValue) => {
                        return Err(ConfigInstrumentError::EmptyValue {
                            instrument,
                            label: label.name,
                        });
                    }
                    Err(ValueSetDefect::DuplicateValue(value)) => {
                        return Err(ConfigInstrumentError::DuplicateValue {
                            instrument,
                            label: label.name,
                            value,
                        });
                    }
                }
                labels.insert(label.name, Arc::from(label.values));
            }
            let buckets = match (&spec.kind, spec.buckets) {
                (ConfigInstrumentKind::Counter, Some(_)) => {
                    return Err(ConfigInstrumentError::BucketsOnCounter { instrument });
                }
                (ConfigInstrumentKind::Counter, None) => None,
                (ConfigInstrumentKind::Histogram, Some(list)) => {
                    validate_bucket_list(&list).map_err(|defect| match defect {
                        BucketDefect::Empty => ConfigInstrumentError::EmptyBucketList {
                            instrument: instrument.clone(),
                        },
                        BucketDefect::TooMany { count } => ConfigInstrumentError::TooManyBuckets {
                            instrument: instrument.clone(),
                            count,
                            max: MAX_HISTOGRAM_BUCKETS,
                        },
                        BucketDefect::Invalid { index, value } => {
                            ConfigInstrumentError::InvalidBucket {
                                instrument: instrument.clone(),
                                index,
                                value,
                            }
                        }
                        BucketDefect::NotIncreasing { index } => {
                            ConfigInstrumentError::BucketsNotIncreasing {
                                instrument: instrument.clone(),
                                index,
                            }
                        }
                    })?;
                    Some(Arc::from(list))
                }
                (ConfigInstrumentKind::Histogram, None) => None,
            };
            declared.push(DeclaredInstrument {
                name: Arc::from(spec.name),
                kind: spec.kind,
                unit: spec.unit,
                labels,
                buckets,
            });
        }
        Ok(declared)
    }

    /// The validated instrument name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The validated instrument kind.
    pub fn kind(&self) -> ConfigInstrumentKind {
        self.kind
    }

    /// The validated instrument unit.
    pub fn unit(&self) -> MetricUnit {
        self.unit
    }

    /// The declared value set of `label`, or `None` when the instrument does
    /// not declare that label.
    pub fn label_values(&self, label: &str) -> Option<&[String]> {
        self.labels.get(label).map(Arc::as_ref)
    }

    /// Every declared label and its value set, sorted by label name.
    pub fn labels(&self) -> impl Iterator<Item = (&str, &[String])> + '_ {
        self.labels
            .iter()
            .map(|(name, values)| (name.as_str(), values.as_ref()))
    }

    /// The validated histogram boundaries, or `None` for the backend default.
    pub fn buckets(&self) -> Option<&[f64]> {
        self.buckets.as_deref()
    }
}

/// Named load-time failures of the context instrument declaration grammar.
///
/// Every variant names the offending instrument and, where one exists, the
/// label or value, so operators can discriminate programmatically.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ConfigInstrumentError {
    /// A name does not match `^app_[a-z][a-z0-9_]{0,58}$`.
    #[error(
        "invalid instrument name `{name}`: context instrument names must match \
         ^app_[a-z][a-z0-9_]{{0,58}}$"
    )]
    InvalidName {
        /// The rejected name.
        name: String,
    },
    /// A name ends in a suffix the backend generates from the unit or kind.
    #[error(
        "instrument name `{name}` ends in the generated suffix `{suffix}`; declare the base \
         name and let the unit and kind generate the suffix"
    )]
    GeneratedNameSuffix {
        /// The rejected name.
        name: String,
        /// The generated suffix the name carries.
        suffix: String,
    },
    /// The same name is declared twice in the list.
    #[error("instrument `{name}` is declared more than once")]
    DuplicateName {
        /// The duplicated name.
        name: String,
    },
    /// The same label name is declared twice on one instrument.
    #[error("instrument `{instrument}` declares the label `{label}` more than once")]
    DuplicateLabelName {
        /// The instrument carrying the duplicate label.
        instrument: String,
        /// The duplicated label name.
        label: String,
    },
    /// A label name does not match the metric identifier grammar.
    #[error(
        "invalid label name `{label}` on instrument `{instrument}`: label names must match \
         ^[a-zA-Z_][a-zA-Z0-9_]*$"
    )]
    InvalidLabelName {
        /// The instrument carrying the label.
        instrument: String,
        /// The rejected label name.
        label: String,
    },
    /// A label uses a name the runtime or a backend reserves.
    #[error(
        "instrument `{instrument}` declares the reserved label `{label}`; \
         `route`, `le`, `quantile`, and `__*` are reserved"
    )]
    ReservedLabelName {
        /// The instrument carrying the reserved label.
        instrument: String,
        /// The rejected label name.
        label: String,
    },
    /// An instrument declared more labels than [`MAX_CONFIG_LABELS`].
    #[error("instrument `{instrument}` declares {count} labels; the maximum is {max}")]
    TooManyLabels {
        /// The instrument with the oversized label list.
        instrument: String,
        /// Number of declared labels.
        count: usize,
        /// The permitted maximum ([`MAX_CONFIG_LABELS`]).
        max: usize,
    },
    /// A label declared more values than [`MAX_CONFIG_LABEL_VALUES`].
    #[error(
        "instrument `{instrument}` label `{label}` declares {count} values; the maximum is {max}"
    )]
    TooManyValues {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the oversized value set.
        label: String,
        /// Number of declared values.
        count: usize,
        /// The permitted maximum ([`MAX_CONFIG_LABEL_VALUES`]).
        max: usize,
    },
    /// A label declared an empty value set.
    #[error("instrument `{instrument}` label `{label}` declares an empty `values` set")]
    EmptyValueSet {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the empty value set.
        label: String,
    },
    /// A label declared an empty string value.
    #[error("instrument `{instrument}` label `{label}` declares an empty value")]
    EmptyValue {
        /// The instrument carrying the label.
        instrument: String,
        /// The label with the empty value.
        label: String,
    },
    /// A label repeated a value or explicitly listed the implicit `other`.
    #[error(
        "instrument `{instrument}` label `{label}` declares duplicate value `{value}` \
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
    /// A counter declared a `buckets` list.
    #[error(
        "instrument `{instrument}` is a counter and cannot declare `buckets`; \
         declare a histogram instead"
    )]
    BucketsOnCounter {
        /// The counter with the rejected bucket list.
        instrument: String,
    },
    /// A histogram declared an explicitly empty `buckets` list.
    #[error(
        "instrument `{instrument}` declares an empty `buckets` list; omit the field to use the \
         backend default"
    )]
    EmptyBucketList {
        /// The instrument with the empty bucket list.
        instrument: String,
    },
    /// A bucket boundary is not finite and greater than zero.
    #[error(
        "instrument `{instrument}` bucket {index} value `{value}` must be finite and greater \
         than zero"
    )]
    InvalidBucket {
        /// The instrument with the invalid boundary.
        instrument: String,
        /// Position of the boundary in the declared list.
        index: usize,
        /// The rejected boundary, rendered for diagnostics.
        value: String,
    },
    /// A bucket boundary does not exceed its predecessor.
    #[error(
        "instrument `{instrument}` buckets must be strictly increasing; bucket {index} is not \
         greater than its predecessor"
    )]
    BucketsNotIncreasing {
        /// The instrument with the non-increasing bucket list.
        instrument: String,
        /// Position of the boundary that fails the ordering rule.
        index: usize,
    },
    /// A histogram declared more boundaries than [`MAX_HISTOGRAM_BUCKETS`].
    #[error("instrument `{instrument}` declares {count} buckets; the maximum is {max}")]
    TooManyBuckets {
        /// The instrument with the oversized bucket list.
        instrument: String,
        /// Number of declared boundaries.
        count: usize,
        /// The permitted maximum ([`MAX_HISTOGRAM_BUCKETS`]).
        max: usize,
    },
}

/// `^app_[a-z][a-z0-9_]{0,58}$` as a hand-written ASCII check (camel-api has no
/// `regex` dependency).
fn is_config_instrument_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("app_") else {
        return false;
    };
    let mut bytes = rest.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    rest.len() <= 59
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The generated suffix `name` carries, checked `_total` first.
fn generated_name_suffix(name: &str) -> Option<&'static str> {
    const SUFFIXES: [&str; 3] = ["_total", "_seconds", "_bytes"];
    SUFFIXES.into_iter().find(|suffix| name.ends_with(*suffix))
}
