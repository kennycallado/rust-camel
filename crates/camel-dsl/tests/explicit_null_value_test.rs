//! Explicit-null value-source test suite (Task 1.1 of OpenSpec change
//! `dsl-explicit-null-value`, bd rc-4dh4c).
//!
//! Records RED observations against unmodified HEAD for explicit `value: null`
//! lowering and guards absent/selector/source_file behavior.

use camel_dsl::{
    DeclarativeStep, LanguageExpressionDef, ValueSourceDef, parse_json_to_declarative,
    parse_yaml_to_declarative,
};
use serde_json::json;
use std::fs;

fn yaml_doc(steps: &str) -> String {
    format!("routes:\n  - id: \"r\"\n    from: \"direct:start\"\n    steps:\n{steps}")
}

fn json_doc(steps: &str) -> String {
    format!("{{\"routes\":[{{\"id\":\"r\",\"from\":\"direct:start\",\"steps\":[{steps}]}}]}}")
}

fn body_cells(yaml_cfg: &str, json_cfg: &str) -> Vec<(&'static str, String, bool)> {
    let mut cells = Vec::new();
    for verb in ["set_body", "transform"] {
        cells.push((
            "YAML",
            yaml_doc(&format!("      - {verb}: {yaml_cfg}\n")),
            false,
        ));
        cells.push((
            "JSON",
            json_doc(&format!("{{\"{verb}\":{json_cfg}}}")),
            true,
        ));
    }
    cells
}

fn parse_first_step(doc: &str, is_json: bool) -> DeclarativeStep {
    let mut routes = if is_json {
        parse_json_to_declarative(doc).expect("JSON doc must parse")
    } else {
        parse_yaml_to_declarative(doc).expect("YAML doc must parse")
    };
    assert_eq!(routes.len(), 1, "exactly one route");
    let route = routes.remove(0);
    route.steps[0].clone()
}

fn rendered_err(doc: &str, is_json: bool) -> String {
    if is_json {
        parse_json_to_declarative(doc)
            .expect_err("route must be rejected")
            .to_string()
    } else {
        parse_yaml_to_declarative(doc)
            .expect_err("route must be rejected")
            .to_string()
    }
}

#[test]
fn set_body_and_transform_value_null_is_json_null_literal() {
    for (fmt, doc, is_json) in body_cells("{value: null}", r#"{"value":null}"#) {
        let value = match parse_first_step(&doc, is_json) {
            DeclarativeStep::SetBody(step) => step.value,
            other => panic!("expected SetBody step in {fmt}, got {other:?}"),
        };
        assert_eq!(
            value,
            ValueSourceDef::Literal(json!(null)),
            "explicit value null must lower to JSON null literal in {fmt}"
        );
    }
}

#[test]
fn set_header_and_set_property_value_null_is_json_null_literal() {
    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc("      - set_header: {key: k, value: null}\n"),
            false,
        ),
        (
            "JSON",
            json_doc(r#"{"set_header":{"key":"k","value":null}}"#),
            true,
        ),
    ] {
        let step = match parse_first_step(&doc, is_json) {
            DeclarativeStep::SetHeader(step) => step,
            other => panic!("expected SetHeader step in {fmt}, got {other:?}"),
        };
        assert_eq!(
            step.value,
            ValueSourceDef::Literal(json!(null)),
            "explicit value null must lower to JSON null literal for {fmt} set_header"
        );
    }

    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc("      - set_property: {name: n, value: null}\n"),
            false,
        ),
        (
            "JSON",
            json_doc(r#"{"set_property":{"name":"n","value":null}}"#),
            true,
        ),
    ] {
        let step = match parse_first_step(&doc, is_json) {
            DeclarativeStep::SetProperty(step) => step,
            other => panic!("expected SetProperty step in {fmt}, got {other:?}"),
        };
        assert_eq!(
            step.value,
            ValueSourceDef::Literal(json!(null)),
            "explicit value null must lower to JSON null literal for {fmt} set_property"
        );
    }
}

#[test]
fn absent_value_with_simple_unchanged() {
    let expected = ValueSourceDef::Expression(LanguageExpressionDef {
        language: "simple".to_string(),
        source: "${body}".to_string(),
    });

    for (fmt, doc, is_json) in body_cells(r#"{simple: "${body}"}"#, r#"{"simple":"${body}"}"#) {
        let value = match parse_first_step(&doc, is_json) {
            DeclarativeStep::SetBody(step) => step.value,
            other => panic!("expected SetBody step in {fmt}, got {other:?}"),
        };
        assert_eq!(
            value, expected,
            "absent value with simple must stay a Simple expression in {fmt}"
        );
    }

    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc("      - set_header: {key: k, simple: \"${body}\"}\n"),
            false,
        ),
        (
            "JSON",
            json_doc(r#"{"set_header":{"key":"k","simple":"${body}"}}"#),
            true,
        ),
    ] {
        let value = match parse_first_step(&doc, is_json) {
            DeclarativeStep::SetHeader(step) => step.value,
            other => panic!("expected SetHeader step in {fmt}, got {other:?}"),
        };
        assert_eq!(
            value, expected,
            "absent value with simple must stay a Simple expression for {fmt} set_header"
        );
    }
}

#[test]
fn value_null_with_valid_selector_is_exactly_one_error() {
    let selector_cases = [
        (
            "simple",
            r#"{value: null, simple: "x"}"#,
            r#"{"value":null,"simple":"x"}"#,
        ),
        (
            "rhai",
            r#"{value: null, rhai: "1 + 1"}"#,
            r#"{"value":null,"rhai":"1 + 1"}"#,
        ),
        (
            "jsonpath",
            r#"{value: null, jsonpath: "$.a"}"#,
            r#"{"value":null,"jsonpath":"$.a"}"#,
        ),
        (
            "xpath",
            r#"{value: null, xpath: "/a"}"#,
            r#"{"value":null,"xpath":"/a"}"#,
        ),
    ];
    for (selector, yaml_cfg, json_cfg) in selector_cases {
        for (fmt, doc, is_json) in body_cells(yaml_cfg, json_cfg) {
            let rendered = rendered_err(&doc, is_json);
            assert!(
                rendered.contains("exactly one value source"),
                "expected exactly-one error for value null + {selector} in {fmt}: {rendered}"
            );
        }
    }
}

#[test]
fn value_null_with_language_source_pair_is_exactly_one_error() {
    for (fmt, doc, is_json) in body_cells(
        r#"{value: null, language: "rhai", source: "1 + 1"}"#,
        r#"{"value":null,"language":"rhai","source":"1 + 1"}"#,
    ) {
        let rendered = rendered_err(&doc, is_json);
        assert!(
            rendered.contains("exactly one value source"),
            "expected exactly-one error for value null + language/source in {fmt}: {rendered}"
        );
    }
}

#[test]
fn value_null_with_language_only_keeps_pair_error() {
    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc("      - set_body: {value: null, language: \"rhai\"}\n"),
            false,
        ),
        (
            "JSON",
            json_doc(r#"{"set_body":{"value":null,"language":"rhai"}}"#),
            true,
        ),
    ] {
        let rendered = rendered_err(&doc, is_json);
        assert!(
            rendered.contains("`language` and `source` must be set together"),
            "expected language/source pair error in {fmt}: {rendered}"
        );
        assert!(
            !rendered.contains("exactly one value source"),
            "pair error must take precedence in {fmt}: {rendered}"
        );
    }
}

#[test]
fn no_source_configs_are_exactly_one_error() {
    for (fmt, doc, is_json) in body_cells("{}", "{}") {
        let rendered = rendered_err(&doc, is_json);
        assert!(
            rendered.contains("exactly one value source"),
            "expected exactly-one error for empty config in {fmt}: {rendered}"
        );
    }

    for (fmt, doc, is_json) in [
        (
            "YAML set_header",
            yaml_doc("      - set_header: {key: k}\n"),
            false,
        ),
        (
            "JSON set_header",
            json_doc(r#"{"set_header":{"key":"k"}}"#),
            true,
        ),
        (
            "YAML set_property",
            yaml_doc("      - set_property: {name: n}\n"),
            false,
        ),
        (
            "JSON set_property",
            json_doc(r#"{"set_property":{"name":"n"}}"#),
            true,
        ),
    ] {
        let rendered = rendered_err(&doc, is_json);
        assert!(
            rendered.contains("exactly one value source"),
            "expected exactly-one error for {fmt}: {rendered}"
        );
    }
}

#[test]
fn value_null_with_missing_source_file_fails_with_file_error_first() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("missing-rc-4dh4c.rhai");
    let path = missing.display();
    let yaml_cfg = format!("{{value: null, source_file: \"{path}\"}}");
    let json_cfg = format!("{{\"value\":null,\"source_file\":\"{path}\"}}");

    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc(&format!("      - set_body: {yaml_cfg}\n")),
            false,
        ),
        (
            "JSON",
            json_doc(&format!("{{\"set_body\":{json_cfg}}}")),
            true,
        ),
    ] {
        let rendered = rendered_err(&doc, is_json);
        assert!(
            rendered.contains("cannot read script file"),
            "expected file read error first in {fmt}: {rendered}"
        );
        assert!(
            rendered.contains("missing-rc-4dh4c.rhai"),
            "error must name missing file in {fmt}: {rendered}"
        );
        assert!(
            !rendered.contains("exactly one value source"),
            "file error must precede exactly-one in {fmt}: {rendered}"
        );
    }
}

#[test]
fn source_file_valid_file_lowers_and_conflicts_with_value_null() {
    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("ok.rhai");
    fs::write(&script, "1 + 1").expect("write fixture");
    let path = script.display();

    let expected = ValueSourceDef::Expression(LanguageExpressionDef {
        language: "rhai".to_string(),
        source: "1 + 1".to_string(),
    });

    let yaml_only = format!("{{source_file: \"{path}\"}}");
    let json_only = format!("{{\"source_file\":\"{path}\"}}");
    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc(&format!("      - set_body: {yaml_only}\n")),
            false,
        ),
        (
            "JSON",
            json_doc(&format!("{{\"set_body\":{json_only}}}")),
            true,
        ),
    ] {
        let value = match parse_first_step(&doc, is_json) {
            DeclarativeStep::SetBody(step) => step.value,
            other => panic!("expected SetBody step in {fmt}, got {other:?}"),
        };
        assert_eq!(
            value, expected,
            "valid source_file must lower to rhai expression in {fmt}"
        );
    }

    let yaml_conflict = format!("{{value: null, source_file: \"{path}\"}}");
    let json_conflict = format!("{{\"value\":null,\"source_file\":\"{path}\"}}");
    for (fmt, doc, is_json) in [
        (
            "YAML",
            yaml_doc(&format!("      - set_body: {yaml_conflict}\n")),
            false,
        ),
        (
            "JSON",
            json_doc(&format!("{{\"set_body\":{json_conflict}}}")),
            true,
        ),
    ] {
        let rendered = rendered_err(&doc, is_json);
        assert!(
            rendered.contains("exactly one value source"),
            "value null + source_file must conflict in {fmt}: {rendered}"
        );
    }
}
