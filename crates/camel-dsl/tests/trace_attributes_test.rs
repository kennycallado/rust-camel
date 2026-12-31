//! Route-level `trace.attributes` load-time validation and compilation tests.

use camel_api::{CamelError, TemplateError, TraceAttributeError, TraceAttributeValue};
use camel_dsl::discovery::{DiscoveryError, EmbeddedDocumentKind, discover_embedded_text};
use camel_dsl::{
    RoutesEnvError, compile_declarative_route_to_canonical, load_from_file_with_env,
    materialize_template, parse_json, parse_routes_with_env, parse_yaml,
    parse_yaml_templated_routes, parse_yaml_templates, parse_yaml_to_declarative,
};

fn expect_camel_err<T>(result: Result<T, CamelError>, context: &str) -> CamelError {
    match result {
        Ok(_) => panic!("{context}"),
        Err(err) => err,
    }
}

fn trace_error(err: CamelError) -> TraceAttributeError {
    let CamelError::TraceAttribute(e) = err else {
        panic!("expected TraceAttribute, got {err:?}");
    };
    e
}

fn route_error_message(err: CamelError) -> String {
    let CamelError::RouteError(msg) = err else {
        panic!("expected RouteError, got {err:?}");
    };
    msg
}

fn yaml_doc_with_trace(id: &str, trace_extra: &str) -> String {
    format!("routes:\n  - id: {id}\n    from: direct:start\n{trace_extra}")
}

fn json_doc_with_trace(id: &str, trace: serde_json::Value) -> String {
    serde_json::json!({
        "routes": [{
            "id": id,
            "from": "direct:start",
            "trace": trace,
        }]
    })
    .to_string()
}

#[test]
fn valid_trace_attributes_load_with_exact_values() {
    let yaml = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: gold\n        app.enabled: true\n        app.tier_count: 3\n";
    let json = serde_json::json!({
        "routes": [{
            "id": "r",
            "from": "direct:start",
            "trace": {
                "attributes": {
                    "app.tier": "gold",
                    "app.enabled": true,
                    "app.tier_count": 3,
                }
            }
        }]
    })
    .to_string();

    for (label, parsed) in [("yaml", parse_yaml(yaml)), ("json", parse_json(&json))] {
        let routes = parsed.unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(routes.len(), 1, "{label}");
        let attrs = routes[0]
            .trace_attributes()
            .unwrap_or_else(|| panic!("{label}: trace_attributes must be Some"));
        assert_eq!(attrs.len(), 3, "{label}");
        assert_eq!(
            attrs.get("app.tier"),
            Some(&TraceAttributeValue::String("gold".into())),
            "{label}"
        );
        assert_eq!(
            attrs.get("app.enabled"),
            Some(&TraceAttributeValue::Bool(true)),
            "{label}"
        );
        assert_eq!(
            attrs.get("app.tier_count"),
            Some(&TraceAttributeValue::Number(serde_json::Number::from(3))),
            "{label}"
        );
    }

    let no_trace_yaml = "routes:\n  - id: r\n    from: direct:start\n";
    let empty_trace_yaml = "routes:\n  - id: r\n    from: direct:start\n    trace: {}\n";
    let empty_attrs_yaml =
        "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes: {}\n";
    for (label, doc) in [
        ("no trace", no_trace_yaml),
        ("empty trace", empty_trace_yaml),
        ("empty attributes", empty_attrs_yaml),
    ] {
        let routes = parse_yaml(doc).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(routes.len(), 1, "{label}");
        assert!(
            routes[0].trace_attributes().is_none(),
            "{label}: expected trace_attributes None, got {:?}",
            routes[0].trace_attributes()
        );
    }

    let no_trace_json = serde_json::json!({
        "routes": [{"id": "r", "from": "direct:start"}]
    })
    .to_string();
    let empty_trace_json = serde_json::json!({
        "routes": [{"id": "r", "from": "direct:start", "trace": {}}]
    })
    .to_string();
    let empty_attrs_json = serde_json::json!({
        "routes": [{"id": "r", "from": "direct:start", "trace": {"attributes": {}}}]
    })
    .to_string();
    for (label, doc) in [
        ("no trace json", no_trace_json),
        ("empty trace json", empty_trace_json),
        ("empty attributes json", empty_attrs_json),
    ] {
        let routes = parse_json(&doc).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(routes.len(), 1, "{label}");
        assert!(routes[0].trace_attributes().is_none(), "{label}");
    }
}

#[test]
fn reserved_key_precedes_grammar_reports_typed_error() {
    let yaml = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        duration_ms: true\n";
    let err = expect_camel_err(parse_yaml(yaml), "reserved key must be rejected");
    assert_eq!(
        trace_error(err),
        TraceAttributeError::ReservedKey {
            route_id: "r".into(),
            key: "duration_ms".into(),
        }
    );
}

#[test]
fn expression_value_reports_typed_error_and_path() {
    let yaml = "routes:\n  - id: r2\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: \"#{header.tier}\"\n";
    let err = expect_camel_err(parse_yaml(yaml), "expression value must be rejected");
    let message = err.to_string();
    assert!(
        message.contains("r2") && message.contains("trace.attributes.app.tier"),
        "message must name route and path, got: {message}"
    );
    assert_eq!(
        trace_error(err),
        TraceAttributeError::ExpressionValue {
            route_id: "r2".into(),
            key: "app.tier".into(),
        }
    );
}

#[test]
fn invalid_keys_report_typed_error() {
    let long_key = format!("{}.{}", "a".repeat(32), "b".repeat(32));
    assert_eq!(long_key.len(), 65);

    let invalid_cases: Vec<String> = vec!["tenant".into(), "App.Tenant".into(), long_key];
    for key in &invalid_cases {
        let yaml = yaml_doc_with_trace(
            "r",
            &format!("    trace:\n      attributes:\n        {key}: true\n"),
        );
        let yaml_err = expect_camel_err(parse_yaml(&yaml), "invalid key must reject YAML");
        assert_eq!(
            trace_error(yaml_err),
            TraceAttributeError::InvalidKey {
                route_id: "r".into(),
                key: key.clone(),
            },
            "yaml key {key}"
        );

        let json =
            json_doc_with_trace("r", serde_json::json!({"attributes": {key.as_str(): true}}));
        let json_err = expect_camel_err(parse_json(&json), "invalid key must reject JSON");
        assert_eq!(
            trace_error(json_err),
            TraceAttributeError::InvalidKey {
                route_id: "r".into(),
                key: key.clone(),
            },
            "json key {key}"
        );
    }

    let reserved_cases = [
        "route_id",
        "camel.expression.class",
        "camel.expression.position",
        "exception.note",
    ];
    for key in reserved_cases {
        let yaml = yaml_doc_with_trace(
            "r",
            &format!("    trace:\n      attributes:\n        {key}: true\n"),
        );
        let yaml_err = expect_camel_err(parse_yaml(&yaml), "reserved key must reject YAML");
        assert_eq!(
            trace_error(yaml_err),
            TraceAttributeError::ReservedKey {
                route_id: "r".into(),
                key: key.into(),
            },
            "yaml key {key}"
        );

        let json = json_doc_with_trace("r", serde_json::json!({"attributes": {key: true}}));
        let json_err = expect_camel_err(parse_json(&json), "reserved key must reject JSON");
        assert_eq!(
            trace_error(json_err),
            TraceAttributeError::ReservedKey {
                route_id: "r".into(),
                key: key.into(),
            },
            "json key {key}"
        );
    }
}

#[test]
fn seventeen_attributes_returns_too_many() {
    let mut yaml =
        String::from("routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n");
    let mut attrs = serde_json::Map::new();
    for i in 0..17 {
        let key = format!("app.k{i}");
        yaml.push_str(&format!("        {key}: {i}\n"));
        attrs.insert(key, serde_json::Value::from(i));
    }
    let yaml_err = expect_camel_err(parse_yaml(&yaml), "17 attributes must reject YAML");
    let message = yaml_err.to_string();
    assert!(
        message.contains("trace.attributes") && !message.contains("trace.attributes."),
        "message must name trace.attributes only, got: {message}"
    );
    assert_eq!(
        trace_error(yaml_err),
        TraceAttributeError::TooManyAttributes {
            route_id: "r".into(),
            count: 17,
            max: 16,
        }
    );

    let json = json_doc_with_trace("r", serde_json::json!({"attributes": attrs}));
    let json_err = expect_camel_err(parse_json(&json), "17 attributes must reject JSON");
    let message = json_err.to_string();
    assert!(
        message.contains("trace.attributes") && !message.contains("trace.attributes."),
        "json message must name trace.attributes only, got: {message}"
    );
    assert_eq!(
        trace_error(json_err),
        TraceAttributeError::TooManyAttributes {
            route_id: "r".into(),
            count: 17,
            max: 16,
        }
    );
}

#[test]
fn string_value_over_256_returns_value_too_long() {
    let value = "a".repeat(257);
    let yaml = format!(
        "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: \"{value}\"\n"
    );
    let err = expect_camel_err(parse_yaml(&yaml), "257-char value must be rejected");
    let message = err.to_string();
    assert!(
        message.contains("r") && message.contains("trace.attributes.app.tier"),
        "message must name route and path, got: {message}"
    );
    assert_eq!(
        trace_error(err),
        TraceAttributeError::ValueTooLong {
            route_id: "r".into(),
            key: "app.tier".into(),
            len: 257,
            max: 256,
        }
    );
}

#[test]
fn shape_errors_name_route_and_path() {
    struct Case {
        id: &'static str,
        yaml_trace: String,
        json_trace: serde_json::Value,
        path: &'static str,
    }

    let cases = vec![
        Case {
            id: "trace-shape-name",
            yaml_trace: "    trace:\n      name: x\n".into(),
            json_trace: serde_json::json!({"name": "x"}),
            path: "trace.name",
        },
        Case {
            id: "trace-shape-scope",
            yaml_trace: "    trace:\n      scope: x\n".into(),
            json_trace: serde_json::json!({"scope": "x"}),
            path: "trace.scope",
        },
        Case {
            id: "trace-shape-events",
            yaml_trace: "    trace:\n      events: x\n".into(),
            json_trace: serde_json::json!({"events": "x"}),
            path: "trace.events",
        },
        Case {
            id: "trace-shape-attrs",
            yaml_trace: "    trace:\n      attributes: not-a-map\n".into(),
            json_trace: serde_json::json!({"attributes": "not-a-map"}),
            path: "trace.attributes",
        },
        Case {
            id: "trace-shape-list",
            yaml_trace:
                "    trace:\n      attributes:\n        app.tier:\n          - a\n          - b\n"
                    .into(),
            json_trace: serde_json::json!({"attributes": {"app.tier": ["a", "b"]}}),
            path: "trace.attributes.app.tier",
        },
        Case {
            id: "trace-shape-map",
            yaml_trace: "    trace:\n      attributes:\n        app.tier:\n          k: v\n".into(),
            json_trace: serde_json::json!({"attributes": {"app.tier": {"k": "v"}}}),
            path: "trace.attributes.app.tier",
        },
        Case {
            id: "trace-shape-null",
            yaml_trace: "    trace: null\n".into(),
            json_trace: serde_json::Value::Null,
            path: "trace",
        },
    ];

    for case in cases {
        let yaml = yaml_doc_with_trace(case.id, &case.yaml_trace);
        let yaml_err = expect_camel_err(parse_yaml(&yaml), "shape error must reject YAML");
        let yaml_msg = route_error_message(yaml_err);
        assert!(
            yaml_msg.contains(case.id) && yaml_msg.contains(case.path),
            "YAML `{}`: message must contain route id and `{}`, got: {yaml_msg}",
            case.id,
            case.path
        );

        let json = json_doc_with_trace(case.id, case.json_trace);
        let json_err = expect_camel_err(parse_json(&json), "shape error must reject JSON");
        let json_msg = route_error_message(json_err);
        assert!(
            json_msg.contains(case.id) && json_msg.contains(case.path),
            "JSON `{}`: message must contain route id and `{}`, got: {json_msg}",
            case.id,
            case.path
        );
    }
}

#[test]
fn env_placeholder_resolves_before_typed_validation() {
    let doc = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: \"${env:APP_TIER}\"\n";
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("trace-env.yaml");
    std::fs::write(&path, doc).expect("fixture write");

    let lookup = |name: &str| (name == "APP_TIER").then(|| "gold".to_string());

    let file_routes =
        load_from_file_with_env(&path, &lookup).expect("file load with APP_TIER must succeed");
    assert_eq!(file_routes.len(), 1);
    let file_attrs = file_routes[0]
        .trace_attributes()
        .expect("file route must carry trace attributes");
    assert_eq!(
        file_attrs.get("app.tier"),
        Some(&TraceAttributeValue::String("gold".into()))
    );

    let env_routes = parse_routes_with_env(doc, &lookup).expect("env parse must succeed");
    assert_eq!(env_routes.len(), 1);
    let env_attrs = env_routes[0]
        .trace_attributes()
        .expect("env route must carry trace attributes");
    assert_eq!(
        env_attrs.get("app.tier"),
        Some(&TraceAttributeValue::String("gold".into()))
    );

    let missing = |_: &str| None;
    match parse_routes_with_env(doc, &missing) {
        Err(RoutesEnvError::Unresolved(var)) => assert_eq!(var, "APP_TIER"),
        Err(RoutesEnvError::Parse(e)) => panic!("expected Unresolved(APP_TIER), got Parse({e})"),
        Ok(_) => panic!("expected Unresolved(APP_TIER), got Ok"),
    }

    let file_err = expect_camel_err(
        load_from_file_with_env(&path, &missing),
        "missing env value must fail file load",
    );
    let CamelError::RouteError(msg) = file_err else {
        panic!("expected RouteError, got {file_err:?}");
    };
    assert!(
        msg.contains("APP_TIER"),
        "message must name APP_TIER, got: {msg}"
    );
}

#[test]
fn invalid_trace_in_multi_route_document_installs_nothing() {
    let yaml = "routes:\n  - id: a\n    from: direct:start\n  - id: bad-multi\n    from: direct:start\n    trace:\n      attributes:\n        tenant: true\n";
    let err = expect_camel_err(
        parse_yaml(yaml),
        "invalid trace in multi-route doc must reject",
    );
    assert_eq!(
        trace_error(err),
        TraceAttributeError::InvalidKey {
            route_id: "bad-multi".into(),
            key: "tenant".into(),
        }
    );
}

#[test]
fn canonical_path_rejects_nonempty_trace_and_reports_loss_when_allowed() {
    let yaml = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: gold\n";
    let routes = parse_yaml_to_declarative(yaml).expect("declarative parse must succeed");
    assert_eq!(routes.len(), 1);
    let route = routes[0].clone();

    let rejected = compile_declarative_route_to_canonical(route.clone(), false)
        .expect_err("non-empty trace must reject canonical path when allow_loss=false");
    assert!(
        matches!(&rejected, CamelError::RouteError(msg) if msg.contains("trace")),
        "expected RouteError naming trace, got: {rejected:?}"
    );

    let (_, report) =
        compile_declarative_route_to_canonical(route, true).expect("allow_loss=true must succeed");
    let report = report.expect("loss report must be Some when trace is dropped");
    assert!(
        report
            .dropped_fields
            .iter()
            .any(|loss| loss.field == "trace"),
        "dropped_fields must contain trace, got: {:?}",
        report.dropped_fields
    );

    let empty_yaml = "routes:\n  - id: r\n    from: direct:start\n    trace: {}\n";
    let empty_routes =
        parse_yaml_to_declarative(empty_yaml).expect("empty trace declarative parse must succeed");
    compile_declarative_route_to_canonical(empty_routes[0].clone(), false)
        .expect("empty trace must convert with allow_loss=false");
}

#[test]
fn env_substituted_trace_keys_load_and_store_attributes() {
    let yaml = r#"routes:
  - id: env-trace-field
    from: direct:start
    trace:
      "${env:TRACE_FIELD}":
        app.tier: gold
"#;
    let lookup = |name: &str| (name == "TRACE_FIELD").then(|| "attributes".to_string());

    let routes = parse_routes_with_env(yaml, &lookup).expect("env-substituted trace key must load");
    assert_eq!(routes.len(), 1);
    let attrs = routes[0]
        .trace_attributes()
        .expect("trace attributes must be present");
    assert_eq!(
        attrs.get("app.tier"),
        Some(&TraceAttributeValue::String("gold".into()))
    );

    let routes =
        discover_embedded_text(yaml, "env-trace.yaml", EmbeddedDocumentKind::Route, &lookup)
            .expect("discovery env-substituted trace key must load");
    assert_eq!(routes.len(), 1);
    let attrs = routes[0]
        .trace_attributes()
        .expect("discovery trace attributes must be present");
    assert_eq!(
        attrs.get("app.tier"),
        Some(&TraceAttributeValue::String("gold".into()))
    );
}

#[test]
fn trace_placeholders_do_not_consume_typed_probe_budget() {
    let yaml = r#"routes:
  - id: probe-budget
    from: direct:start
    startup_order: "${env:SO}"
    trace:
      attributes:
        app.v1: "${env:V1}"
        app.v2: "${env:V2}"
        app.v3: "${env:V3}"
        app.v4: "${env:V4}"
        app.v5: "${env:V5}"
        app.v6: "${env:V6}"
        app.v7: "${env:V7}"
        app.v8: "${env:V8}"
"#;
    let lookup = |name: &str| {
        (name == "SO" || matches!(name, "V1" | "V2" | "V3" | "V4" | "V5" | "V6" | "V7" | "V8"))
            .then(|| "1".to_string())
    };

    let routes =
        parse_routes_with_env(yaml, &lookup).expect("trace placeholders must not exhaust probe");
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].startup_order(), 1);
    let attrs = routes[0]
        .trace_attributes()
        .expect("trace attributes must be present");
    for i in 1..=8 {
        assert_eq!(
            attrs.get(&format!("app.v{i}")),
            Some(&TraceAttributeValue::String("1".into())),
            "app.v{i} must remain a string"
        );
    }
}

#[test]
fn loader_last_wins_duplicate_trace_attributes() {
    let yaml = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: [invalid]\n        app.tier: gold\n        app.enabled: true\n        app.enabled: false\n";
    let json = r#"{"routes":[{"id":"r","from":"direct:start","trace":{"attributes":{"app.tier":["invalid"],"app.tier":"gold","app.enabled":true,"app.enabled":false}}}]}"#;

    for (label, parsed) in [("yaml", parse_yaml(yaml)), ("json", parse_json(json))] {
        let routes = parsed.unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(routes.len(), 1, "{label}");
        let attrs = routes[0]
            .trace_attributes()
            .unwrap_or_else(|| panic!("{label}: trace_attributes must be Some"));
        assert_eq!(
            attrs.get("app.tier"),
            Some(&TraceAttributeValue::String("gold".into())),
            "{label}: last duplicate must win"
        );
        assert_eq!(
            attrs.get("app.enabled"),
            Some(&TraceAttributeValue::Bool(false)),
            "{label}: last duplicate must win"
        );
        assert_eq!(
            attrs.len(),
            2,
            "{label}: duplicates collapse in effective map"
        );
    }
}

#[test]
fn invalid_last_duplicate_trace_attribute_rejected() {
    let yaml_expr = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: gold\n        app.tier: \"#{header.tier}\"\n";
    let json_expr = r##"{"routes":[{"id":"r","from":"direct:start","trace":{"attributes":{"app.tier":"gold","app.tier":"#{header.tier}"}}}]}"##;
    for (label, parsed) in [
        ("yaml", parse_yaml(yaml_expr)),
        ("json", parse_json(json_expr)),
    ] {
        let err = expect_camel_err(
            parsed,
            &format!("{label}: invalid last duplicate must fail"),
        );
        assert_eq!(
            trace_error(err),
            TraceAttributeError::ExpressionValue {
                route_id: "r".into(),
                key: "app.tier".into(),
            },
            "{label}"
        );
    }

    let yaml_shape = "routes:\n  - id: r\n    from: direct:start\n    trace:\n      attributes:\n        app.tier: gold\n        app.tier: [invalid]\n";
    let json_shape = r#"{"routes":[{"id":"r","from":"direct:start","trace":{"attributes":{"app.tier":"gold","app.tier":["invalid"]}}}]}"#;
    for (label, parsed) in [
        ("yaml", parse_yaml(yaml_shape)),
        ("json", parse_json(json_shape)),
    ] {
        let err = expect_camel_err(
            parsed,
            &format!("{label}: invalid last duplicate must fail"),
        );
        let msg = route_error_message(err);
        assert!(
            msg.contains("r") && msg.contains("trace.attributes.app.tier"),
            "{label}: message must name route id and path, got: {msg}"
        );
    }
}

#[test]
fn canonical_path_accepts_empty_programmatic_trace_attributes() {
    let yaml = "routes:\n  - id: r\n    from: direct:start\n";
    let mut routes = parse_yaml_to_declarative(yaml).expect("declarative parse must succeed");
    routes[0].trace_attributes = Some(std::collections::BTreeMap::new());
    let (_, report) = compile_declarative_route_to_canonical(routes.remove(0), false)
        .expect("empty trace attribute map must be accepted on canonical path");
    assert!(
        report.is_none(),
        "empty trace attribute map must not report loss, got: {report:?}"
    );
}

#[test]
fn discovery_preserves_typed_trace_attribute_error() {
    let lookup = |_: &str| None;
    let cases = [
        (
            "disc.yaml",
            "routes:\n  - id: disc-yaml\n    from: direct:start\n    trace:\n      attributes:\n        tenant: true\n",
            "disc-yaml",
        ),
        (
            "disc.json",
            r#"{"routes":[{"id":"disc-json","from":"direct:start","trace":{"attributes":{"tenant":true}}}]}"#,
            "disc-json",
        ),
    ];
    for (source_name, doc, route_id) in cases {
        let err =
            match discover_embedded_text(doc, source_name, EmbeddedDocumentKind::Route, &lookup) {
                Ok(_) => panic!("invalid trace must fail discovery for {source_name}"),
                Err(e) => e,
            };
        match err {
            DiscoveryError::TraceAttribute { path, source } => {
                assert!(
                    path.contains(source_name),
                    "path must name the source, got: {path}"
                );
                let CamelError::TraceAttribute(trace_err) = source else {
                    panic!("expected CamelError::TraceAttribute source, got: {source:?}");
                };
                assert_eq!(
                    trace_err,
                    TraceAttributeError::InvalidKey {
                        route_id: route_id.into(),
                        key: "tenant".into(),
                    },
                    "{source_name}"
                );
            }
            other => panic!("expected DiscoveryError::TraceAttribute, got: {other:?}"),
        }
    }
}

#[test]
fn templated_trace_semantic_error_preserves_instance_id_and_type() {
    let yaml = r#"routes: []
templates:
  - id: trace-tpl
    parameters: []
    routes:
      - id: base
        from: "direct:start"
        trace:
          attributes:
            tenant: true
templated_routes:
  - route_template_ref: trace-tpl
    route_id: instance
    parameters: {}
"#;
    let templates = parse_yaml_templates(yaml).expect("templates must parse");
    let templated = parse_yaml_templated_routes(yaml).expect("templated routes must parse");
    let err = match materialize_template(&templates[0], &templated[0]) {
        Ok(_) => panic!("invalid trace in templated route must fail materialization"),
        Err(e) => e,
    };
    let CamelError::TraceAttribute(e) = err else {
        panic!("expected TraceAttribute, got {err:?}");
    };
    assert_eq!(
        e,
        TraceAttributeError::InvalidKey {
            route_id: "instance".into(),
            key: "tenant".into(),
        }
    );

    let lookup = |_: &str| None;
    let err = match discover_embedded_text(
        yaml,
        "trace-template.yaml",
        EmbeddedDocumentKind::Route,
        &lookup,
    ) {
        Ok(_) => panic!("discovery must reject invalid trace in templated route"),
        Err(e) => e,
    };
    let DiscoveryError::MaterializationFailures { failures } = err else {
        panic!("expected MaterializationFailures, got {err:?}");
    };
    assert_eq!(failures.len(), 1);
    match &failures[0].error {
        TemplateError::TraceAttribute(e) => assert_eq!(
            e,
            &TraceAttributeError::InvalidKey {
                route_id: "instance".into(),
                key: "tenant".into(),
            }
        ),
        other => panic!("expected TemplateError::TraceAttribute, got {other:?}"),
    }
}

#[test]
fn templated_trace_shape_error_names_instance_not_base() {
    let yaml = r#"routes: []
templates:
  - id: shape-tpl
    parameters: []
    routes:
      - id: base
        from: "direct:start"
        trace:
          name: x
templated_routes:
  - route_template_ref: shape-tpl
    route_id: instance
    parameters: {}
"#;
    let templates = parse_yaml_templates(yaml).expect("templates must parse");
    let templated = parse_yaml_templated_routes(yaml).expect("templated routes must parse");
    let err = match materialize_template(&templates[0], &templated[0]) {
        Ok(_) => panic!("invalid trace shape in templated route must fail materialization"),
        Err(e) => e,
    };
    let CamelError::RouteError(msg) = err else {
        panic!("expected RouteError, got {err:?}");
    };
    assert!(msg.contains("trace.name"), "message must name path: {msg}");
    assert!(
        msg.contains("instance"),
        "message must name instance id: {msg}"
    );
    assert!(
        !msg.contains("route `base`"),
        "message must not name the template body id: {msg}"
    );
}

fn schema_validator() -> jsonschema::Validator {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("schemas/dsl/route-schema.json");
    let raw =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let schema: serde_json::Value =
        serde_json::from_str(&raw).expect("route-schema.json must parse as JSON");
    jsonschema::validator_for(&schema).expect("route-schema.json must compile")
}

#[test]
fn schema_accepts_omitted_and_rejects_null_trace() {
    let validator = schema_validator();

    let route_with_trace = |trace: Option<serde_json::Value>| {
        let mut route = serde_json::json!({
            "id": "r",
            "from": "direct:a",
            "steps": [{"to": "log:x"}],
        });
        if let Some(trace) = trace {
            route["trace"] = trace;
        }
        serde_json::json!({ "routes": [route] })
    };

    let omitted = route_with_trace(None);
    let errors: Vec<_> = validator.iter_errors(&omitted).collect();
    assert!(
        errors.is_empty(),
        "route without trace must validate, got: {errors:?}"
    );

    let attributes = route_with_trace(Some(serde_json::json!({
        "attributes": {"app.tier": "gold"}
    })));
    let errors: Vec<_> = validator.iter_errors(&attributes).collect();
    assert!(
        errors.is_empty(),
        "route with trace.attributes must validate, got: {errors:?}"
    );

    let null_trace = route_with_trace(Some(serde_json::Value::Null));
    assert!(
        validator.validate(&null_trace).is_err(),
        "trace: null must be rejected by the schema, but validation passed"
    );

    let named_trace = route_with_trace(Some(serde_json::json!({"name": "x"})));
    assert!(
        validator.validate(&named_trace).is_err(),
        "trace with unknown key `name` must be rejected by the schema, but validation passed"
    );
}
