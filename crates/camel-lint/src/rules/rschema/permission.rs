//! Permission value-source walker — the targeted exactly-one
//! diagnostics for `security_policy.permission` `resource`/`action`
//! value specs (rc-gddb2, rc-lkbqi).
//!
//! Extracted verbatim from `rschema.rs` (rc-2ov6p): the recursive walk
//! of collapsed Option-wrapper `anyOf` error contexts that recovers the
//! instance paths of exactly-one oneOf failures of
//! `RouteDslPermissionValueSource`, plus the field-context and
//! found-set renderers those diagnostics use. Non-permission oneOf
//! failures keep their generic collapsed diagnostics.
//!
//! The injected exactly-one oneOf failure carries schema path
//! `/$defs/RouteDslPermissionValueSource/oneOf` (re-confirmed live on
//! the workspace's jsonschema 0.60.2; the targeted tests fail loudly
//! if a future version changes the form). Matching is segment-anchored
//! — the adjacent raw pointer tokens `RouteDslPermissionValueSource`
//! then `oneOf` — not substring: a SUFFIX-named def such as
//! `LegacyRouteDslPermissionValueSource` embeds the marker contiguously
//! and false-matched under the old substring guard, whereas
//! `RouteDslPermissionValueSourceExtended` does NOT embed it (bd
//! rc-bu7gt's claimed false-match shape was wrong; the probe-confirmed
//! class is suffix-named defs). `schema_path()` returns `&Location`;
//! only `as_str()` is usable here because
//! `Location::segments()`/`iter()` discard empty pointer tokens, which
//! would weaken the raw adjacency anchor.

use jsonschema::error::{ValidationError, ValidationErrorKind};

/// True when `schema_path` carries the adjacent raw pointer tokens
/// `RouteDslPermissionValueSource` then `oneOf` (the injected oneOf
/// schema path `/$defs/RouteDslPermissionValueSource/oneOf`).
///
/// Splits `schema_path` on `/` RAW — empty pointer tokens are
/// preserved, unlike `Location::segments()`/`iter()`. A path such as
/// `/$defs/RouteDslPermissionValueSource//oneOf` (empty pointer token
/// between the def and `oneOf`) must NOT match: raw adjacency keeps
/// the old substring guard's exactness while killing the suffix-named
/// false-match class. No allocation.
fn is_permission_value_source_oneof(schema_path: &str) -> bool {
    let mut prev = "";
    for segment in schema_path.split('/') {
        if prev == "RouteDslPermissionValueSource" && segment == "oneOf" {
            return true;
        }
        prev = segment;
    }
    false
}

/// The `RouteDslPermissionPolicy` child key a validator instance path
/// ends with (`resource` or `action`), if any — the field context for a
/// targeted exactly-one permission value-source diagnostic.
///
/// Splits the raw validator instance path on `/` (dropping the empty
/// first segment) and matches the LAST segment. Only
/// `RouteDslPermissionPolicy` carries these child keys, so the tail IS
/// the field context regardless of the prefix (envelope depth, route
/// index, rest/mcp nesting).
pub(super) fn permission_value_source_field(instance_path: &str) -> Option<&'static str> {
    let mut last = "";
    for segment in instance_path.split('/').filter(|s| !s.is_empty()) {
        last = segment;
    }
    match last {
        "resource" => Some("resource"),
        "action" => Some("action"),
        _ => None,
    }
}

/// Render the found-set of a permission value-source instance: the keys
/// among `literal`, `header`, `property` whose value is non-null, joined
/// in that canonical order (regardless of authored order); `none set`
/// when the collection is empty (a non-object or missing instance
/// reports `none set` too — `Value::get` yields `None` there).
pub(super) fn found_sources(value: &serde_json::Value) -> String {
    let found = non_null_source_keys(value);
    if found.is_empty() {
        "none set".to_string()
    } else {
        found.join(", ")
    }
}

/// The keys among `literal`, `header`, `property` whose value is
/// non-null in a permission value-source instance, in that canonical
/// order (regardless of authored order). The count drives the
/// targeted-diagnostic gate: exactly one means the oneOf failed on the
/// value's TYPE, zero or several on the cardinality.
pub(super) fn non_null_source_keys(value: &serde_json::Value) -> Vec<&'static str> {
    let mut found: Vec<&'static str> = Vec::new();
    for key in ["literal", "header", "property"] {
        if value.get(key).is_some_and(|v| !v.is_null()) {
            found.push(key);
        }
    }
    found
}

/// Recursively collect the instance paths of every exactly-one oneOf
/// failure of `RouteDslPermissionValueSource` buried inside a collapsed
/// error tree (jsonschema 0.60 nests branch errors as owned
/// `ValidationError<'static>` inside the `AnyOf`/`OneOfNotValid`
/// contexts, so owned paths avoid borrowed-error gymnastics).
///
/// - a `OneOfNotValid` whose schema path carries the adjacent raw
///   segment pair `RouteDslPermissionValueSource` / `oneOf` is a match:
///   push its instance path and stop descending (the branch errors
///   below it are per-branch `required` noise);
/// - any other `AnyOf`/`OneOfNotValid` may still bury a match deeper:
///   recurse into every nested error of every branch;
/// - every other kind cannot bury a permission oneOf failure: skip.
pub(super) fn collect_permission_oneof_paths(err: &ValidationError<'_>, out: &mut Vec<String>) {
    match err.kind() {
        ValidationErrorKind::OneOfNotValid { .. }
            if is_permission_value_source_oneof(err.schema_path().as_str()) =>
        {
            out.push(err.instance_path().as_str().to_owned());
        }
        ValidationErrorKind::AnyOf { context } | ValidationErrorKind::OneOfNotValid { context } => {
            for branch in context {
                for nested in branch {
                    collect_permission_oneof_paths(nested, out);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn oneof_schema(def_name: &str) -> serde_json::Value {
        let branch = |key: &str| {
            json!({
                "type": "object",
                "properties": { key: { "type": "string" } },
                "required": [key],
                "additionalProperties": false,
            })
        };
        let mut defs = serde_json::Map::new();
        defs.insert(
            def_name.to_string(),
            json!({
                "oneOf": [
                    branch("literal"),
                    branch("header"),
                    branch("property"),
                ]
            }),
        );
        json!({
            "$defs": defs,
            "type": "object",
            "properties": {
                "resource": { "$ref": format!("#/$defs/{def_name}") }
            },
            "additionalProperties": false,
        })
    }

    fn collected_paths(err: &ValidationError<'_>) -> Vec<String> {
        let mut out = Vec::new();
        collect_permission_oneof_paths(err, &mut out);
        out
    }

    #[test]
    fn permission_oneof_real_def_matches() {
        let schema = oneof_schema("RouteDslPermissionValueSource");
        let instance = json!({ "resource": {} });
        let validator = jsonschema::validator_for(&schema).expect("hand-written schema compiles");
        let mut out = Vec::new();
        for err in validator.iter_errors(&instance) {
            collect_permission_oneof_paths(&err, &mut out);
        }
        assert_eq!(out, vec!["/resource".to_string()]);
    }

    #[test]
    fn permission_oneof_suffix_named_def_does_not_match() {
        let schema = oneof_schema("LegacyRouteDslPermissionValueSource");
        let instance = json!({ "resource": {} });
        let validator = jsonschema::validator_for(&schema).expect("hand-written schema compiles");
        let mut out = Vec::new();
        for err in validator.iter_errors(&instance) {
            collect_permission_oneof_paths(&err, &mut out);
        }
        assert!(out.is_empty(), "suffix-named def must not match: {out:?}");
    }

    #[test]
    fn permission_oneof_extended_named_def_does_not_match() {
        let schema = oneof_schema("RouteDslPermissionValueSourceExtended");
        let instance = json!({ "resource": {} });
        let validator = jsonschema::validator_for(&schema).expect("hand-written schema compiles");
        let mut out = Vec::new();
        for err in validator.iter_errors(&instance) {
            collect_permission_oneof_paths(&err, &mut out);
        }
        assert!(out.is_empty(), "extended-named def must not match: {out:?}");
    }

    #[test]
    fn permission_oneof_branch_required_noise_skipped() {
        let schema = oneof_schema("RouteDslPermissionValueSource");
        let instance = json!({ "resource": {} });
        let validator = jsonschema::validator_for(&schema).expect("hand-written schema compiles");
        let mut oneof_errors = validator
            .iter_errors(&instance)
            .filter(|err| matches!(err.kind(), ValidationErrorKind::OneOfNotValid { .. }));
        let oneof = oneof_errors
            .next()
            .expect("validation must surface one top-level OneOfNotValid");
        assert!(
            oneof_errors.next().is_none(),
            "expected a single top-level OneOfNotValid"
        );
        let ValidationErrorKind::OneOfNotValid { context } = oneof.kind() else {
            unreachable!("filtered to OneOfNotValid");
        };
        assert_eq!(
            context.len(),
            3,
            "expected one error group per oneOf branch"
        );
        for (idx, group) in context.iter().enumerate() {
            assert!(
                !group.is_empty(),
                "branch group {idx} must carry its required noise"
            );
            assert!(
                group
                    .iter()
                    .any(|e| matches!(e.kind(), ValidationErrorKind::Required { .. })),
                "branch group {idx} must contain a Required error"
            );
            for nested in group {
                let out = collected_paths(nested);
                assert!(
                    out.is_empty(),
                    "branch Required noise must not match (branch {idx}): {out:?}"
                );
            }
        }
    }

    #[test]
    fn permission_oneof_empty_pointer_token_does_not_match() {
        assert!(!is_permission_value_source_oneof(
            "/$defs/RouteDslPermissionValueSource//oneOf"
        ));
        assert!(is_permission_value_source_oneof(
            "/$defs/RouteDslPermissionValueSource/oneOf"
        ));
    }
}
