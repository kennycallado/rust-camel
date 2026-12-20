//! Explicit-null log message test suite (Task 1 of OpenSpec change
//! `log-value-explicit-null`, bd rc-16tpl).
//!
//! `log: {message: {value: null}}` is not a meaningful log message: explicit
//! `null` is rejected at load with a specific diagnostic, while absent-value
//! and non-null forms lower unchanged.

use camel_api::CamelError;
use camel_dsl::route_ast::LogMessageExpr;
use camel_dsl::{
    DeclarativeStep, LanguageExpressionDef, LogLevelDef, LogStepDef, ValueSourceDef,
    parse_json_to_declarative, parse_yaml_to_declarative,
};
use serde_json::Value;
use std::fs;

const NULL_ERROR: &str = "log.message: `value: null` is not a valid log message value; set `value` to a string or remove it";

const EXACTLY_ONE_ERROR: &str = "log.message must define exactly one value source: `value`, `language+source`, `source_file`, `simple`, `rhai`, `jsonpath`, `xpath`, `js`, or `minijinja`";

fn yaml_doc(steps: &str) -> String {
    format!("routes:\n  - id: \"r\"\n    from: \"direct:start\"\n    steps:\n{steps}")
}

fn json_doc(steps: &str) -> String {
    format!("{{\"routes\":[{{\"id\":\"r\",\"from\":\"direct:start\",\"steps\":[{steps}]}}]}}")
}

fn route_err_payload(doc: &str, is_json: bool) -> String {
    let err = if is_json {
        parse_json_to_declarative(doc).expect_err("route must be rejected")
    } else {
        parse_yaml_to_declarative(doc).expect_err("route must be rejected")
    };
    let CamelError::RouteError(payload) = err else {
        panic!("expected CamelError::RouteError, got {err:?}");
    };
    let prefix = if is_json {
        "JSON DSL error: "
    } else {
        "YAML DSL error: "
    };
    payload
        .strip_prefix(prefix)
        .unwrap_or_else(|| panic!("payload {payload:?} missing {prefix:?} prefix"))
        .to_string()
}

fn log_step(doc: &str, is_json: bool) -> LogStepDef {
    let mut routes = if is_json {
        parse_json_to_declarative(doc).expect("JSON doc must parse")
    } else {
        parse_yaml_to_declarative(doc).expect("YAML doc must parse")
    };
    assert_eq!(routes.len(), 1, "exactly one route");
    let route = routes.remove(0);
    match route.steps.into_iter().next() {
        Some(DeclarativeStep::Log(step)) => step,
        other => panic!("expected Log step, got {other:?}"),
    }
}

fn parse_log_step(doc: &str, is_json: bool) -> (ValueSourceDef, LogLevelDef) {
    let step = log_step(doc, is_json);
    (step.message, step.level)
}

fn simple(source: &str) -> ValueSourceDef {
    ValueSourceDef::Expression(LanguageExpressionDef {
        language: "simple".to_string(),
        source: source.to_string(),
    })
}

fn expr(language: &str, source: &str) -> ValueSourceDef {
    ValueSourceDef::Expression(LanguageExpressionDef {
        language: language.to_string(),
        source: source.to_string(),
    })
}

fn log_cells(yaml_body: &str, json_body: &str) -> Vec<(&'static str, String, bool)> {
    vec![
        (
            "YAML",
            yaml_doc(&format!("      - log: {yaml_body}\n")),
            false,
        ),
        ("JSON", json_doc(&format!("{{\"log\":{json_body}}}")), true),
    ]
}

#[test]
fn log_explicit_null_rejected() {
    let selector_forms: Vec<(&str, &str)> = vec![
        (r#"simple: "Got ${body}""#, r#""simple":"Got ${body}""#),
        (
            r#"language: "rhai", source: "1 + 1""#,
            r#""language":"rhai","source":"1 + 1""#,
        ),
        (
            r#"source_file: "hello.rhai""#,
            r#""source_file":"hello.rhai""#,
        ),
        (r#"rhai: "1 + 1""#, r#""rhai":"1 + 1""#),
        (r#"jsonpath: "$.a""#, r#""jsonpath":"$.a""#),
        (r#"xpath: "/a/b""#, r#""xpath":"/a/b""#),
        (r#"js: "exchange.id""#, r#""js":"exchange.id""#),
        (r#"minijinja: "{{ body }}""#, r#""minijinja":"{{ body }}""#),
    ];

    let mut cells = Vec::new();
    cells.push((
        "YAML",
        yaml_doc("      - log: {message: {value: null}}\n"),
        false,
    ));
    cells.push((
        "JSON",
        json_doc(r#"{"log":{"message":{"value":null}}}"#),
        true,
    ));
    for (yaml_sel, json_sel) in &selector_forms {
        cells.push((
            "YAML",
            yaml_doc(&format!(
                "      - log: {{message: {{value: null, {yaml_sel}}}}}\n"
            )),
            false,
        ));
        cells.push((
            "JSON",
            json_doc(&format!(
                "{{\"log\":{{\"message\":{{\"value\":null,{json_sel}}}}}}}"
            )),
            true,
        ));
    }
    cells.push((
        "YAML",
        yaml_doc("      - log: {message: {value: null}, level: \"bogus\"}\n"),
        false,
    ));
    cells.push((
        "JSON",
        json_doc(r#"{"log":{"message":{"value":null},"level":"bogus"}}"#),
        true,
    ));

    for (fmt, doc, is_json) in cells {
        let payload = route_err_payload(&doc, is_json);
        assert_eq!(
            payload, NULL_ERROR,
            "explicit null log message must be rejected with the specific payload in {fmt}: {doc}"
        );
        assert!(
            !payload.contains("exactly one value source"),
            "null diagnostic must not fall through to the generic count error in {fmt}"
        );
    }
}

#[test]
fn log_explicit_null_precedes_source_file_resolution() {
    let dir = tempfile::tempdir().expect("tempdir");
    let abs = dir.path().join("hello.rhai");
    fs::write(&abs, "1 + 1").expect("write fixture");
    let path_json = serde_json::to_string(abs.to_str().expect("utf-8 path")).expect("json path");
    let abs_str = abs.to_str().expect("utf-8 path");

    // (a) absent value with source_file still resolves through the file.
    let expected = expr("rhai", "1 + 1");
    for (fmt, doc, is_json) in log_cells(
        &format!("{{message: {{source_file: {path_json}}}}}"),
        &format!("{{\"message\":{{\"source_file\":{path_json}}}}}"),
    ) {
        let (message, _level) = parse_log_step(&doc, is_json);
        assert_eq!(
            message, expected,
            "source_file still resolves to rhai expression in {fmt}"
        );
    }

    // (b) value: null with the file PRESENT is rejected with the null payload.
    for (fmt, doc, is_json) in log_cells(
        &format!("{{message: {{value: null, source_file: {path_json}}}}}"),
        &format!("{{\"message\":{{\"value\":null,\"source_file\":{path_json}}}}}"),
    ) {
        let payload = route_err_payload(&doc, is_json);
        assert_eq!(
            payload, NULL_ERROR,
            "explicit null must beat source_file resolution in {fmt} ({abs_str})"
        );
    }

    // (c) file removed: still the null payload, not a file-IO error.
    fs::remove_file(&abs).expect("remove fixture");
    for (fmt, doc, is_json) in log_cells(
        &format!("{{message: {{value: null, source_file: {path_json}}}}}"),
        &format!("{{\"message\":{{\"value\":null,\"source_file\":{path_json}}}}}"),
    ) {
        let payload = route_err_payload(&doc, is_json);
        assert_eq!(
            payload, NULL_ERROR,
            "explicit null must beat missing-file IO error in {fmt} ({abs_str})"
        );
    }
}

#[test]
fn log_non_null_forms_unchanged() {
    let dir = tempfile::tempdir().expect("tempdir");
    let abs = dir.path().join("hello.rhai");
    fs::write(&abs, "1 + 1").expect("write fixture");
    let path_json = serde_json::to_string(abs.to_str().expect("utf-8 path")).expect("json path");
    let source_file_yaml = format!("{{message: {{source_file: {path_json}}}}}");
    let source_file_json = format!("{{\"message\":{{\"source_file\":{path_json}}}}}");

    let cases: Vec<(&str, String, String, ValueSourceDef)> = vec![
        (
            "bare log step",
            r#""Got ${header.h}""#.to_string(),
            r#""Got ${header.h}""#.to_string(),
            simple("Got ${header.h}"),
        ),
        (
            "message literal plain",
            r#"{message: "plain"}"#.to_string(),
            r#"{"message":"plain"}"#.to_string(),
            simple("plain"),
        ),
        (
            "value plain",
            r#"{message: {value: "plain"}}"#.to_string(),
            r#"{"message":{"value":"plain"}}"#.to_string(),
            ValueSourceDef::Literal(Value::String("plain".to_string())),
        ),
        (
            "value null string",
            r#"{message: {value: "null"}}"#.to_string(),
            r#"{"message":{"value":"null"}}"#.to_string(),
            ValueSourceDef::Literal(Value::String("null".to_string())),
        ),
        (
            "value slot string",
            r#"{message: {value: "Got ${header.h}"}}"#.to_string(),
            r#"{"message":{"value":"Got ${header.h}"}}"#.to_string(),
            simple("Got ${header.h}"),
        ),
        (
            "simple selector",
            r#"{message: {simple: "Got ${body}"}}"#.to_string(),
            r#"{"message":{"simple":"Got ${body}"}}"#.to_string(),
            simple("Got ${body}"),
        ),
        (
            "language plus source",
            r#"{message: {language: "simple", source: "Got ${body}"}}"#.to_string(),
            r#"{"message":{"language":"simple","source":"Got ${body}"}}"#.to_string(),
            simple("Got ${body}"),
        ),
        (
            "rhai selector",
            r#"{message: {rhai: "1 + 1"}}"#.to_string(),
            r#"{"message":{"rhai":"1 + 1"}}"#.to_string(),
            expr("rhai", "1 + 1"),
        ),
        (
            "jsonpath selector",
            r#"{message: {jsonpath: "$.a"}}"#.to_string(),
            r#"{"message":{"jsonpath":"$.a"}}"#.to_string(),
            expr("jsonpath", "$.a"),
        ),
        (
            "xpath selector",
            r#"{message: {xpath: "/a/b"}}"#.to_string(),
            r#"{"message":{"xpath":"/a/b"}}"#.to_string(),
            expr("xpath", "/a/b"),
        ),
        (
            "source_file selector",
            source_file_yaml,
            source_file_json,
            expr("rhai", "1 + 1"),
        ),
    ];

    for (label, yaml_body, json_body, expected) in cases {
        for (fmt, doc, is_json) in log_cells(&yaml_body, &json_body) {
            let (message, _level) = parse_log_step(&doc, is_json);
            assert_eq!(
                message, expected,
                "non-null form `{label}` must lower unchanged in {fmt}"
            );
        }
    }

    // Config literal with level keeps the configured level.
    for (fmt, doc, is_json) in log_cells(
        r#"{message: "plain", level: "warn"}"#,
        r#"{"message":"plain","level":"warn"}"#,
    ) {
        let (message, level) = parse_log_step(&doc, is_json);
        assert_eq!(message, simple("plain"), "literal message in {fmt}");
        assert_eq!(
            level,
            LogLevelDef::Warn,
            "configured warn level must be preserved in {fmt}"
        );
    }

    // value + simple is still the exact exactly-one value source error.
    for (fmt, doc, is_json) in log_cells(
        r#"{message: {value: "x", simple: "y"}}"#,
        r#"{"message":{"value":"x","simple":"y"}}"#,
    ) {
        let payload = route_err_payload(&doc, is_json);
        assert_eq!(
            payload, EXACTLY_ONE_ERROR,
            "value plus simple must hit the exact exactly-one error in {fmt}"
        );
    }

    // Literal message with a bogus level still raises the unsupported-level error.
    for (fmt, doc, is_json) in log_cells(
        r#"{message: "plain", level: "bogus"}"#,
        r#"{"message":"plain","level":"bogus"}"#,
    ) {
        let payload = route_err_payload(&doc, is_json);
        assert!(
            payload.contains("unsupported log level `bogus`"),
            "bogus level must be reported in {fmt}, got {payload:?}"
        );
    }
}

#[test]
fn log_value_field_serialization_round_trip() {
    let absent: LogMessageExpr = serde_json::from_str("{}").expect("empty struct deserializes");
    assert!(absent.value.is_none(), "absent value must be None");

    let null: LogMessageExpr =
        serde_json::from_str(r#"{"value":null}"#).expect("null value deserializes");
    assert_eq!(null.value, Some(None), "explicit null must be Some(None)");

    let string: LogMessageExpr =
        serde_json::from_str(r#"{"value":"x"}"#).expect("string value deserializes");
    assert_eq!(
        string.value,
        Some(Some("x".to_string())),
        "present string must be Some(Some(\"x\"))"
    );

    let absent_json = serde_json::to_value(&absent).expect("serialize absent");
    assert!(
        absent_json.get("value").is_none(),
        "absent value must serialize as omitted, got {absent_json}"
    );
    let null_json = serde_json::to_value(&null).expect("serialize null");
    assert_eq!(
        null_json.get("value"),
        Some(&Value::Null),
        "explicit null must serialize as null, got {null_json}"
    );
    let string_json = serde_json::to_value(&string).expect("serialize string");
    assert_eq!(
        string_json.get("value"),
        Some(&Value::String("x".to_string())),
        "present string must serialize as \"x\", got {string_json}"
    );

    let absent_rt: LogMessageExpr = serde_json::from_value(absent_json).expect("round-trip absent");
    assert_eq!(absent_rt.value, None, "absent round-trips to None");

    let null_rt: LogMessageExpr = serde_json::from_value(null_json).expect("round-trip null");
    assert_eq!(null_rt.value, Some(None), "null round-trips to Some(None)");

    let string_rt: LogMessageExpr = serde_json::from_value(string_json).expect("round-trip string");
    assert_eq!(
        string_rt.value,
        Some(Some("x".to_string())),
        "string round-trips to Some(Some(\"x\"))"
    );
}
