//! Schema validation: every JSON example under examples/json-dsl/ must
//! conform to the committed schemas/dsl/route-schema.json.
//!
//! Negative test: a deliberately-malformed route is rejected.
//!
//! Uses jsonschema 0.46 API: `validator_for(&schema)` returns
//! `Result<Validator, ValidationError>`, and `Validator::validate(&instance)`
//! returns `Result<(), ValidationError>` (single error, not iterator). For
//! collecting ALL errors use `Validator::iter_errors(&instance)`.

use std::path::{Path, PathBuf};

use jsonschema::validator_for;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn schema_path() -> PathBuf {
    workspace_root().join("schemas/dsl/route-schema.json")
}

fn examples_dir() -> PathBuf {
    workspace_root().join("examples/json-dsl/config")
}

fn load_raw(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn load_json(path: &Path) -> serde_json::Value {
    let raw = load_raw(path);
    serde_json::from_str(&raw).expect("JSON must parse")
}

#[test]
fn schema_compiles() {
    let schema = load_json(&schema_path());
    validator_for(&schema).expect("DSL schema must compile");
}

#[test]
fn all_json_examples_validate() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let dir = examples_dir();
    let mut checked = 0;
    for entry in std::fs::read_dir(&dir).expect("examples dir readable") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let raw = load_raw(&path);
        let example = load_json(&path);
        // Use iter_errors to collect all failures (not just the first).
        let errors: Vec<_> = validator.iter_errors(&example).collect();
        if !errors.is_empty() {
            let msgs: Vec<String> = errors.iter().map(|e| format!("  - {e}")).collect();
            panic!(
                "example {} failed schema validation:\n{}",
                path.display(),
                msgs.join("\n")
            );
        }
        // Schema conformance alone is not enough: the example must also
        // deserialize into the declarative model, or schema/field drift
        // lets an example pass here but fail at route load time.
        if let Err(e) = camel_dsl::parse_json_to_declarative(&raw) {
            panic!(
                "example {} failed serde deserialization into the DSL model: {e}",
                path.display()
            );
        }
        checked += 1;
    }
    assert!(checked >= 1, "expected at least one example, found 0");
}

#[test]
fn negative_test_rejects_malformed_route() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let malformed: serde_json::Value = serde_json::json!({
        "routes": "this should be an array, not a string"
    });
    // validate() returns Result<(), ValidationError> in 0.46 — single error.
    assert!(
        validator.validate(&malformed).is_err(),
        "malformed route should be rejected by schema, but validation passed"
    );
}

#[test]
fn schema_validation_accepts_circuit_breaker_fallback() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let valid: serde_json::Value = serde_json::json!({
        "routes": [
            {
                "id": "cb-fallback-demo",
                "from": "timer:tick?period=8000&repeatCount=1",
                "circuit_breaker": {
                    "failure_threshold": 1,
                    "open_duration_ms": 60000,
                    "fallback": [
                        { "cache_peek_stale": { "key": "tile-xyz" } }
                    ]
                },
                "steps": [
                    { "log": "upstream fetch" }
                ]
            }
        ]
    });

    let errors: Vec<_> = validator.iter_errors(&valid).collect();
    assert!(
        errors.is_empty(),
        "route with circuit_breaker.fallback should validate, got: {errors:?}"
    );
}

#[test]
fn schema_validation_rejects_unknown_circuit_breaker_field() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let invalid: serde_json::Value = serde_json::json!({
        "routes": [
            {
                "id": "cb-unknown-field",
                "from": "timer:tick",
                "circuit_breaker": {
                    "failure_threshold": 1,
                    "unknown_key": 1
                }
            }
        ]
    });

    assert!(
        validator.validate(&invalid).is_err(),
        "unknown field under circuit_breaker must be rejected by schema, but validation passed"
    );
}

#[test]
fn schema_validation_accepts_cache_admin_route() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let valid: serde_json::Value = serde_json::json!({
        "routes": [
            {
                "id": "cache-admin",
                "from": "direct:start",
                "steps": [
                    { "cache_clear": { "repository": "memory" } },
                    { "cache_stats": {} }
                ]
            }
        ]
    });

    let errors: Vec<_> = validator.iter_errors(&valid).collect();
    assert!(
        errors.is_empty(),
        "route with cache_clear/cache_stats should validate, got: {errors:?}"
    );
}

#[test]
fn schema_validation_rejects_unknown_cache_clear_field() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let invalid: serde_json::Value = serde_json::json!({
        "routes": [
            {
                "id": "cache-clear-unknown",
                "from": "direct:start",
                "steps": [
                    { "cache_clear": { "repo": "memory" } }
                ]
            }
        ]
    });

    assert!(
        validator.validate(&invalid).is_err(),
        "unknown field under cache_clear must be rejected by schema, but validation passed"
    );
}

#[test]
fn schema_validation_accepts_cache_invalidate_key_prefix() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let valid: serde_json::Value = serde_json::json!({
        "routes": [
            {
                "id": "cache-invalidate-prefix",
                "from": "direct:start",
                "steps": [
                    { "cache_invalidate": { "key_prefix": "ns:" } }
                ]
            }
        ]
    });

    let errors: Vec<_> = validator.iter_errors(&valid).collect();
    assert!(
        errors.is_empty(),
        "route with cache_invalidate.key_prefix should validate, got: {errors:?}"
    );
}

#[test]
fn schema_validation_accepts_cache_coalesce_misses() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    let valid: serde_json::Value = serde_json::json!({
        "routes": [
            {
                "id": "cache-coalesce",
                "from": "direct:start",
                "steps": [
                    {
                        "cache": {
                            "key": "k",
                            "coalesce_misses": true,
                            "on_miss": [ { "log": "miss" } ]
                        }
                    }
                ]
            }
        ]
    });

    let errors: Vec<_> = validator.iter_errors(&valid).collect();
    assert!(
        errors.is_empty(),
        "route with cache.coalesce_misses should validate, got: {errors:?}"
    );
}

#[test]
fn schema_rejects_bare_map_both_verbs() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    for step in [
        serde_json::json!({ "set_body": { "constant": "ok" } }),
        serde_json::json!({ "transform": { "constant": "ok" } }),
    ] {
        let route = serde_json::json!({
            "routes": [
                { "id": "bare-map", "from": "direct:start", "steps": [ step ] }
            ]
        });
        let errors: Vec<_> = validator.iter_errors(&route).collect();
        assert!(
            !errors.is_empty(),
            "bare map under set_body/transform must be rejected, got none for {route}"
        );
    }
}

#[test]
fn schema_accepts_wrapped_object_both_verbs() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    for step in [
        serde_json::json!({ "set_body": { "value": { "constant": "ok" } } }),
        serde_json::json!({ "transform": { "value": { "constant": "ok" } } }),
    ] {
        let route = serde_json::json!({
            "routes": [
                { "id": "wrapped-object", "from": "direct:start", "steps": [ step ] }
            ]
        });
        let errors: Vec<_> = validator.iter_errors(&route).collect();
        assert!(
            errors.is_empty(),
            "wrapped object under set_body/transform must validate, got: {errors:?}"
        );
    }
}

#[test]
fn schema_accepts_valid_configs_both_verbs() {
    let schema = load_json(&schema_path());
    let validator = validator_for(&schema).expect("schema compiles");

    for step in [
        serde_json::json!({ "set_body": { "simple": "${body}" } }),
        serde_json::json!({ "transform": { "simple": "${body}" } }),
        serde_json::json!({ "set_body": { "language": "simple", "source": "${body}" } }),
        serde_json::json!({ "transform": { "language": "simple", "source": "${body}" } }),
    ] {
        let route = serde_json::json!({
            "routes": [
                { "id": "valid-config", "from": "direct:start", "steps": [ step ] }
            ]
        });
        let errors: Vec<_> = validator.iter_errors(&route).collect();
        assert!(
            errors.is_empty(),
            "valid config under set_body/transform must validate, got: {errors:?}"
        );
    }
}

#[test]
fn dsl_schema_publishes_description_and_annotations() {
    // The committed schema must publish the MCP tool metadata surface:
    // `description` and `annotations` are optional properties of
    // RouteDslMcpTool, `annotations` admits exactly the five honoured MCP
    // hints (deny_unknown_fields => additionalProperties: false), and the
    // flat ts_dir artifacts for both types exist on disk.
    let schema = load_json(&schema_path());
    let tool = &schema["$defs"]["RouteDslMcpTool"];
    let properties = tool["properties"]
        .as_object()
        .expect("RouteDslMcpTool must publish a properties object");

    assert!(
        properties.contains_key("description"),
        "RouteDslMcpTool.properties must define `description`, got keys: {:?}",
        properties.keys().collect::<Vec<_>>()
    );
    assert!(
        properties.contains_key("annotations"),
        "RouteDslMcpTool.properties must define `annotations`, got keys: {:?}",
        properties.keys().collect::<Vec<_>>()
    );

    let required: Vec<&str> = tool["required"]
        .as_array()
        .expect("RouteDslMcpTool must have a required array")
        .iter()
        .map(|v| v.as_str().expect("required entries are strings"))
        .collect();
    assert!(
        !required.contains(&"description"),
        "`description` must be optional, required: {required:?}"
    );
    assert!(
        !required.contains(&"annotations"),
        "`annotations` must be optional, required: {required:?}"
    );

    // schemars hoists the nested struct to `$defs` and the property is an
    // `anyOf` of `$ref` + null; resolve the reference before inspecting it.
    let annotations = &properties["annotations"];
    let annotations = annotations["$ref"]
        .as_str()
        .or_else(|| {
            annotations["anyOf"]
                .as_array()
                .and_then(|variants| variants.iter().find_map(|v| v["$ref"].as_str()))
        })
        .and_then(|ref_path| ref_path.strip_prefix("#/$defs/"))
        .map(|name| &schema["$defs"][name])
        .expect("annotations must reference a $defs definition");
    let annotation_properties = annotations["properties"]
        .as_object()
        .expect("annotations must publish a properties object");
    let mut honoured: Vec<&str> = annotation_properties.keys().map(String::as_str).collect();
    honoured.sort_unstable();
    assert_eq!(
        honoured,
        vec![
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
            "readOnlyHint",
            "title",
        ],
        "annotations must admit exactly the five honoured keys"
    );
    assert_eq!(
        annotations["additionalProperties"],
        serde_json::Value::Bool(false),
        "annotations must reject unknown keys (deny_unknown_fields)"
    );

    for name in ["RouteDslMcpTool", "RouteDslMcpToolAnnotations"] {
        let path = workspace_root().join(format!("schemas/ts/{name}.ts"));
        assert!(
            path.is_file(),
            "flat ts_dir artifact {} must exist",
            path.display()
        );
    }
}

#[test]
fn schema_publishes_the_metric_step() {
    // The committed schema must publish the `metric` step and its whole
    // grammar surface. schemars keys `$defs` by the bare Rust name, so the
    // metric types appear unqualified.
    let schema = load_json(&schema_path());
    let defs = schema["$defs"]
        .as_object()
        .expect("schema must publish $defs");

    let metric_step = defs.get("MetricStep").expect("$defs.MetricStep must exist");
    assert!(
        metric_step["properties"]
            .as_object()
            .is_some_and(|properties| properties.contains_key("metric")),
        "$defs.MetricStep must declare a `metric` property, got: {metric_step}"
    );

    let spec = defs
        .get("MetricStepSpec")
        .expect("$defs.MetricStepSpec must exist");
    let spec_properties = spec["properties"]
        .as_object()
        .expect("MetricStepSpec must publish a properties object");
    for instrument in ["inc", "record"] {
        assert!(
            spec_properties.contains_key(instrument),
            "MetricStepSpec.properties must define `{instrument}`, got keys: {:?}",
            spec_properties.keys().collect::<Vec<_>>()
        );
    }
    // At least one instrument is enforced at load, so neither is required.
    let spec_required: Vec<&str> = spec["required"]
        .as_array()
        .map(|required| {
            required
                .iter()
                .map(|v| v.as_str().expect("required entries are strings"))
                .collect()
        })
        .unwrap_or_default();
    for instrument in ["inc", "record"] {
        assert!(
            !spec_required.contains(&instrument),
            "`{instrument}` must be optional, required: {spec_required:?}"
        );
    }

    let label = defs.get("LabelExpr").expect("$defs.LabelExpr must exist");
    let variants = label["anyOf"]
        .as_array()
        .expect("LabelExpr must be an anyOf union");
    assert!(
        variants
            .iter()
            .any(|variant| variant["type"] == serde_json::Value::String("string".into())),
        "LabelExpr must admit the literal string branch, got: {variants:?}"
    );
    let branch_ref = |name: &str| {
        variants
            .iter()
            .find(|variant| {
                variant["$ref"]
                    .as_str()
                    .and_then(|ref_path| ref_path.strip_prefix("#/$defs/"))
                    == Some(name)
            })
            .unwrap_or_else(|| panic!("LabelExpr must reference $defs/{name}, got: {variants:?}"))
    };
    for (name, fields) in [
        (
            "ProjectedLabel",
            &["header", "property", "values"] as &[&str],
        ),
        ("OpenLabel", &["simple"]),
    ] {
        let target = branch_ref(name);
        let target_name = target["$ref"]
            .as_str()
            .expect("branch is a $ref")
            .strip_prefix("#/$defs/")
            .expect("branch references $defs");
        let properties = defs[target_name]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("$defs.{target_name} must publish a properties object"));
        for field in fields {
            assert!(
                properties.contains_key(*field),
                "$defs.{target_name}.properties must define `{field}`, got keys: {:?}",
                properties.keys().collect::<Vec<_>>()
            );
        }
    }

    let value = defs
        .get("HistogramValueSpec")
        .expect("$defs.HistogramValueSpec must exist");
    let value_properties = value["properties"]
        .as_object()
        .expect("HistogramValueSpec must publish a properties object");
    for field in ["header", "max"] {
        assert!(
            value_properties.contains_key(field),
            "HistogramValueSpec.properties must define `{field}`, got keys: {:?}",
            value_properties.keys().collect::<Vec<_>>()
        );
    }

    let histogram = defs
        .get("HistogramSpec")
        .expect("$defs.HistogramSpec must exist");
    let histogram_properties = histogram["properties"]
        .as_object()
        .expect("HistogramSpec must publish a properties object");
    let buckets = histogram_properties.get("buckets").unwrap_or_else(|| {
        panic!(
            "HistogramSpec.properties must define `buckets`, got keys: {:?}",
            histogram_properties.keys().collect::<Vec<_>>()
        )
    });
    assert!(
        buckets["type"]
            .as_array()
            .is_some_and(|types| types.iter().any(|kind| kind == "array")),
        "buckets must be published as an array, got: {buckets}"
    );
}

#[test]
fn cache_invalidate_both_key_and_key_prefix_rejected_at_compile() {
    let yaml = r#"
routes:
  - id: cache-invalidate-both
    from: direct:start
    steps:
      - cache_invalidate:
          key: "k"
          key_prefix: "ns:"
"#;
    let routes = camel_dsl::parse_yaml_to_declarative(yaml).expect("YAML must parse");
    let step = routes[0].steps[0].clone();
    let err = camel_dsl::compile_declarative_step(step)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("exactly one of"),
        "both key and key_prefix must be rejected at compile, got: {err}"
    );
}
