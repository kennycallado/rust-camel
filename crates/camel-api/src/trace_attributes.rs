//! Route-level trace attribute grammar, value type, and validation errors.
//!
//! Route `trace.attributes` entries enrich the root span with literal metadata.
//! Keys are lowercase ASCII dotted paths and values are scalar strings, bools,
//! or numbers. Validation is fail-closed at route load time so the runtime
//! exporter never sees an unresolvable expression, a reserved key, or an
//! unbounded value.

use std::collections::BTreeMap;

/// Maximum number of trace attributes declared on a single route.
pub const MAX_TRACE_ATTRIBUTES: usize = 16;

/// Maximum length, in characters, of a trace attribute key.
pub const MAX_TRACE_ATTRIBUTE_KEY_LEN: usize = 64;

/// Maximum length, in characters, of a string trace attribute value.
pub const MAX_TRACE_ATTRIBUTE_VALUE_LEN: usize = 256;

/// A literal scalar value attached to the root span as a trace attribute.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(untagged))]
pub enum TraceAttributeValue {
    /// A string value.
    String(String),
    /// A boolean value.
    Bool(bool),
    /// A numeric value.
    Number(serde_json::Number),
}

impl TraceAttributeValue {
    /// Converts a JSON value into a trace attribute value.
    ///
    /// Returns `Some` only for JSON strings, booleans, and numbers; `null`,
    /// arrays, and objects are rejected with `None`.
    #[must_use]
    pub fn from_json(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::String(s) => Some(Self::String(s.clone())),
            serde_json::Value::Bool(b) => Some(Self::Bool(*b)),
            serde_json::Value::Number(n) => Some(Self::Number(n.clone())),
            _ => None,
        }
    }
}

/// Validation failure for route-level trace attributes.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TraceAttributeError {
    /// A key does not match the lowercase dotted grammar.
    #[error("route `{route_id}`: invalid trace attribute key `{key}` at trace.attributes.{key}")]
    InvalidKey {
        /// Route that declared the attribute.
        route_id: String,
        /// The offending attribute key.
        key: String,
    },

    /// A key collides with a reserved runtime/span attribute.
    #[error("route `{route_id}`: trace attribute `{key}` is reserved (trace.attributes.{key})")]
    ReservedKey {
        /// Route that declared the attribute.
        route_id: String,
        /// The reserved attribute key.
        key: String,
    },

    /// A string value still contains a template expression marker.
    #[error(
        "route `{route_id}`: trace attribute at trace.attributes.{key} must be a literal value (expression syntax is not allowed)"
    )]
    ExpressionValue {
        /// Route that declared the attribute.
        route_id: String,
        /// The offending attribute key.
        key: String,
    },

    /// A string value exceeds the maximum length.
    #[error(
        "route `{route_id}`: trace attribute at trace.attributes.{key} is too long ({len} > {max} characters)"
    )]
    ValueTooLong {
        /// Route that declared the attribute.
        route_id: String,
        /// The offending attribute key.
        key: String,
        /// Value length in characters.
        len: usize,
        /// Maximum allowed length in characters.
        max: usize,
    },

    /// The route declares more attributes than the cap allows.
    #[error("route `{route_id}`: too many trace attributes at trace.attributes ({count} > {max})")]
    TooManyAttributes {
        /// Route that declared the attributes.
        route_id: String,
        /// Number of declared attributes.
        count: usize,
        /// Maximum allowed attribute count.
        max: usize,
    },
}

/// Returns `true` when `key` is reserved for runtime or span-owned metadata.
///
/// Reserved keys cannot be set through route `trace.attributes`, regardless
/// of whether they satisfy the key grammar.
#[must_use]
pub fn is_reserved_trace_attribute_key(key: &str) -> bool {
    matches!(
        key,
        "messaging.system"
            | "route_id"
            | "correlation_id"
            | "step_index"
            | "duration_ms"
            | "camel.expression.class"
            | "camel.expression.position"
    ) || key.starts_with("exception.")
}

/// Returns `true` when `key` matches the trace attribute key grammar.
///
/// A key is at most 64 characters, has at least two dot-separated segments,
/// every segment is non-empty, starts with a lowercase ASCII letter, and
/// continues with lowercase ASCII letters, digits, `_`, or `-`.
#[must_use]
pub fn is_valid_trace_attribute_key(key: &str) -> bool {
    if key.chars().count() > MAX_TRACE_ATTRIBUTE_KEY_LEN {
        return false;
    }
    let mut segments = 0usize;
    for segment in key.split('.') {
        segments += 1;
        let mut chars = segment.chars();
        match chars.next() {
            Some(first) if first.is_ascii_lowercase() => {}
            _ => return false,
        }
        if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') {
            return false;
        }
    }
    segments >= 2
}

/// Validates route-level trace attributes in `BTreeMap` key order.
///
/// Checks, in order: the attribute count cap, then for each entry the
/// reserved-key list, the key grammar, and finally string values (residual
/// expression markers before the length cap). Booleans and numbers always
/// pass the value checks.
pub fn validate_trace_attributes(
    route_id: &str,
    attributes: &BTreeMap<String, TraceAttributeValue>,
) -> Result<(), TraceAttributeError> {
    if attributes.len() > MAX_TRACE_ATTRIBUTES {
        return Err(TraceAttributeError::TooManyAttributes {
            route_id: route_id.to_string(),
            count: attributes.len(),
            max: MAX_TRACE_ATTRIBUTES,
        });
    }
    for (key, value) in attributes {
        if is_reserved_trace_attribute_key(key) {
            return Err(TraceAttributeError::ReservedKey {
                route_id: route_id.to_string(),
                key: key.clone(),
            });
        }
        if !is_valid_trace_attribute_key(key) {
            return Err(TraceAttributeError::InvalidKey {
                route_id: route_id.to_string(),
                key: key.clone(),
            });
        }
        if let TraceAttributeValue::String(s) = value {
            if s.contains("${") || s.contains("#{") {
                return Err(TraceAttributeError::ExpressionValue {
                    route_id: route_id.to_string(),
                    key: key.clone(),
                });
            }
            let len = s.chars().count();
            if len > MAX_TRACE_ATTRIBUTE_VALUE_LEN {
                return Err(TraceAttributeError::ValueTooLong {
                    route_id: route_id.to_string(),
                    key: key.clone(),
                    len,
                    max: MAX_TRACE_ATTRIBUTE_VALUE_LEN,
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn attrs(entries: &[(&str, TraceAttributeValue)]) -> BTreeMap<String, TraceAttributeValue> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn key_grammar_accepts_lowercase_dotted_segments() {
        assert!(is_valid_trace_attribute_key("app.tier"), "app.tier");
        assert!(is_valid_trace_attribute_key("a.b-c.d_e"), "a.b-c.d_e");

        let max_key = format!("a.{}", "b".repeat(62));
        assert_eq!(max_key.chars().count(), 64);
        assert!(is_valid_trace_attribute_key(&max_key), "64-char key");

        assert!(!is_valid_trace_attribute_key("tenant"), "tenant");
        assert!(!is_valid_trace_attribute_key("App.Tenant"), "App.Tenant");
        assert!(!is_valid_trace_attribute_key("a..b"), "a..b");
        assert!(!is_valid_trace_attribute_key(".a.b"), ".a.b");
        assert!(!is_valid_trace_attribute_key("a.b."), "a.b.");

        let too_long = format!("a.{}", "b".repeat(63));
        assert_eq!(too_long.chars().count(), 65);
        assert!(!is_valid_trace_attribute_key(&too_long), "65-char key");
    }

    #[test]
    fn reserved_key_detection_precedes_grammar() {
        let reserved = [
            "messaging.system",
            "route_id",
            "correlation_id",
            "step_index",
            "duration_ms",
            "camel.expression.class",
            "camel.expression.position",
            "exception.note",
        ];
        for key in reserved {
            let map = attrs(&[(key, TraceAttributeValue::Bool(true))]);
            assert_eq!(
                validate_trace_attributes("r", &map),
                Err(TraceAttributeError::ReservedKey {
                    route_id: "r".into(),
                    key: key.into(),
                }),
                "reserved key {key}"
            );
        }

        let map = attrs(&[("exception", TraceAttributeValue::Bool(true))]);
        assert_eq!(
            validate_trace_attributes("r", &map),
            Err(TraceAttributeError::InvalidKey {
                route_id: "r".into(),
                key: "exception".into(),
            })
        );
    }

    #[test]
    fn too_many_attributes_reports_count_cap_and_path() {
        let mut entries: Vec<(String, TraceAttributeValue)> = (0..17)
            .map(|i| (format!("app.k{i}"), TraceAttributeValue::String("x".into())))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let map: BTreeMap<String, TraceAttributeValue> = entries.into_iter().collect();
        let err = validate_trace_attributes("count-route", &map).expect_err("17 attrs must fail");
        assert_eq!(
            err,
            TraceAttributeError::TooManyAttributes {
                route_id: "count-route".into(),
                count: 17,
                max: 16,
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("count-route"), "missing route: {msg}");
        assert!(msg.contains("trace.attributes"), "missing path: {msg}");
        assert!(
            !msg.contains("trace.attributes."),
            "too-many message must not name an entry path: {msg}"
        );
    }

    #[test]
    fn value_too_long_reports_len_and_path() {
        let map = attrs(&[("app.tier", TraceAttributeValue::String("x".repeat(257)))]);
        let err = validate_trace_attributes("len-route", &map).expect_err("257 chars must fail");
        assert_eq!(
            err,
            TraceAttributeError::ValueTooLong {
                route_id: "len-route".into(),
                key: "app.tier".into(),
                len: 257,
                max: 256,
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("len-route"), "missing route: {msg}");
        assert!(
            msg.contains("trace.attributes.app.tier"),
            "missing path: {msg}"
        );
    }

    #[test]
    fn residual_expression_value_rejected() {
        let map = attrs(&[(
            "app.tier",
            TraceAttributeValue::String("#{header.tier}".into()),
        )]);
        let err = validate_trace_attributes("expr-route", &map).expect_err("fixture A must fail");
        assert_eq!(
            err,
            TraceAttributeError::ExpressionValue {
                route_id: "expr-route".into(),
                key: "app.tier".into(),
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("expr-route"), "missing route: {msg}");
        assert!(
            msg.contains("trace.attributes.app.tier"),
            "missing path: {msg}"
        );

        let map = attrs(&[("app.other", TraceAttributeValue::String("x${env:Y}".into()))]);
        let err = validate_trace_attributes("expr-route", &map).expect_err("fixture B must fail");
        assert_eq!(
            err,
            TraceAttributeError::ExpressionValue {
                route_id: "expr-route".into(),
                key: "app.other".into(),
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("expr-route"), "missing route: {msg}");
        assert!(
            msg.contains("trace.attributes.app.other"),
            "missing path: {msg}"
        );
    }

    #[test]
    fn from_json_rejects_non_scalar_values() {
        assert_eq!(
            TraceAttributeValue::from_json(&serde_json::json!("s")),
            Some(TraceAttributeValue::String("s".into()))
        );
        assert_eq!(
            TraceAttributeValue::from_json(&serde_json::json!(true)),
            Some(TraceAttributeValue::Bool(true))
        );
        assert_eq!(
            TraceAttributeValue::from_json(&serde_json::json!(42)),
            Some(TraceAttributeValue::Number(serde_json::Number::from(42)))
        );
        assert_eq!(
            TraceAttributeValue::from_json(&serde_json::Value::Null),
            None
        );
        assert_eq!(
            TraceAttributeValue::from_json(&serde_json::json!([1, 2, 3])),
            None
        );
        assert_eq!(
            TraceAttributeValue::from_json(&serde_json::json!({"a": 1})),
            None
        );
    }

    #[test]
    fn bool_and_number_values_pass() {
        let map = attrs(&[
            ("app.tier", TraceAttributeValue::String("gold".into())),
            ("app.enabled", TraceAttributeValue::Bool(true)),
            (
                "app.count",
                TraceAttributeValue::Number(serde_json::Number::from(42)),
            ),
        ]);
        assert_eq!(validate_trace_attributes("ok-route", &map), Ok(()));
    }
}
