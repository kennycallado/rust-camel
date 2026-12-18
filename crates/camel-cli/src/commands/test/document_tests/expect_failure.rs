use super::*;

use camel_api::Body;
use camel_component_mock::BodyMatcher;

/// Base unit-tier document: one inline `direct:start` → `mock:out` route and
/// one `direct:` input. No `expects` key — callers append the field under
/// test.
fn doc_with(extra: &str) -> String {
    format!(
        r#"
routes:
  - id: r1
    from: "direct:start"
    to: "mock:out"
inputs:
  - to: "direct:start"
    body: x
{extra}
"#
    )
}

fn err_of(yaml: &str) -> TestDocError {
    match parse_test_document(yaml) {
        Ok(doc) => panic!("document should fail to parse, got: {doc:?}"),
        Err(e) => e,
    }
}

#[test]
fn expect_failure_bare_empty_mapping_parses() {
    let doc = parse_test_document(&doc_with("expectFailure: {}"))
        .expect("bare expectFailure should parse"); // allow-unwrap
    assert!(doc.expect_failure.is_some());
    let expect_failure = doc.expect_failure.as_ref().expect("expect_failure present"); // allow-unwrap
    assert!(expect_failure.message.is_none());
}

#[test]
fn expect_failure_bare_string_message_parses() {
    let doc = parse_test_document(&doc_with(r#"expectFailure: {message: "boom"}"#))
        .expect("bare string expectFailure.message should parse"); // allow-unwrap
    let expect_failure = doc.expect_failure.as_ref().expect("expect_failure present"); // allow-unwrap
    assert!(matches!(
        expect_failure.message,
        Some(BodyMatcher::Equals(Body::Text(ref s))) if s == "boom"
    ));
}

#[test]
fn expect_failure_regex_message_parses() {
    let doc = parse_test_document(&doc_with(
        r#"expectFailure: {message: {regex: "fail bean [a-z]+"}}"#,
    ))
    .expect("regex expectFailure.message should parse"); // allow-unwrap
    let expect_failure = doc.expect_failure.as_ref().expect("expect_failure present"); // allow-unwrap
    assert!(matches!(
        expect_failure.message,
        Some(BodyMatcher::Regex(_))
    ));
}

#[test]
fn expect_failure_admits_empty_expects() {
    let doc = parse_test_document(&doc_with("expects: {}\nexpectFailure: {}"))
        .expect("expectFailure should admit empty expects"); // allow-unwrap
    assert!(doc.expect_failure.is_some());
}

#[test]
fn expect_failure_null_rejected() {
    let err = err_of(&doc_with("expectFailure:"));
    assert!(
        matches!(
            err,
            TestDocError::InvalidExpectFailure(ref msg) if msg.contains("empty mapping")
        ),
        "expected InvalidExpectFailure naming empty mapping, got: {err:?}"
    );
}

#[test]
fn expect_failure_non_mapping_rejected() {
    let err = err_of(&doc_with("expectFailure: boom"));
    assert!(
        matches!(
            err,
            TestDocError::InvalidExpectFailure(ref msg) if msg.contains("empty mapping")
        ),
        "expected InvalidExpectFailure naming empty mapping, got: {err:?}"
    );
}

#[test]
fn expect_failure_unknown_key_rejected() {
    let err = err_of(&doc_with(r#"expectFailure: {msg: "x"}"#));
    let TestDocError::InvalidExpectFailure(msg) = &err else {
        panic!("expected InvalidExpectFailure, got: {err:?}");
    };
    assert!(
        msg.contains("msg"),
        "message must name the unknown key `msg`, got: {msg}"
    );
    assert!(
        msg.contains("message"),
        "message must name the accepted `message` key, got: {msg}"
    );
}

#[test]
fn expect_failure_message_null_rejected() {
    let err = err_of(&doc_with("expectFailure: {message: null}"));
    assert!(
        matches!(
            err,
            TestDocError::InvalidExpectFailure(ref msg) if msg.contains("takes a matcher")
        ),
        "expected InvalidExpectFailure naming matcher requirement, got: {err:?}"
    );
}

#[test]
fn expect_failure_message_unknown_key_rejected() {
    let err = err_of(&doc_with("expectFailure: {message: {foo: 1}}"));
    let TestDocError::InvalidMatcher(msg) = &err else {
        panic!("expected InvalidMatcher, got: {err:?}");
    };
    assert!(
        msg.contains("expectFailure.message"),
        "message must name the field, got: {msg}"
    );
    assert!(
        msg.contains("unknown matcher key"),
        "message must state unknown matcher key, got: {msg}"
    );
}

#[test]
fn expect_failure_message_multi_key_rejected() {
    let err = err_of(&doc_with(
        r#"expectFailure: {message: {equals: "a", regex: "b"}}"#,
    ));
    assert!(
        matches!(err, TestDocError::InvalidMatcher(_)),
        "expected InvalidMatcher for multi-key matcher map, got: {err:?}"
    );
}

#[test]
fn expect_failure_invalid_regex_rejected() {
    let err = err_of(&doc_with(r#"expectFailure: {message: {regex: "(["}}"#));
    assert!(
        matches!(
            err,
            TestDocError::InvalidMatcher(ref msg) if msg.contains("invalid regex")
        ),
        "expected InvalidMatcher naming invalid regex, got: {err:?}"
    );
}

#[test]
fn expect_failure_with_expects_rejected() {
    let err = err_of(&doc_with(
        "expects:\n  mock:out:\n    count: 1\nexpectFailure: {}",
    ));
    let TestDocError::InvalidExpectFailure(msg) = &err else {
        panic!("expected InvalidExpectFailure, got: {err:?}");
    };
    assert!(
        msg.contains("mutually exclusive"),
        "message must state mutual exclusion, got: {msg}"
    );
    assert!(
        msg.contains("expectFailure"),
        "message must name expectFailure, got: {msg}"
    );
    assert!(
        msg.contains("expects"),
        "message must name expects, got: {msg}"
    );
}

#[test]
fn expect_failure_with_sequence_rejected() {
    let err = err_of(&doc_with("sequence: [mock:a, mock:b]\nexpectFailure: {}"));
    let TestDocError::InvalidExpectFailure(msg) = &err else {
        panic!("expected InvalidExpectFailure, got: {err:?}");
    };
    assert!(
        msg.contains("sequence"),
        "message must name sequence, got: {msg}"
    );
    assert!(
        msg.contains("expectFailure"),
        "message must name expectFailure, got: {msg}"
    );
}

#[test]
fn expect_failure_with_expect_reply_rejected() {
    let yaml = r#"
routes:
  - id: r1
    from: "direct:start"
    to: "mock:out"
inputs:
  - to: "direct:start"
    body: x
    expectReply:
      body: x
expectFailure: {}
"#;
    let err = err_of(yaml);
    let TestDocError::InvalidExpectFailure(msg) = &err else {
        panic!("expected InvalidExpectFailure, got: {err:?}");
    };
    assert!(
        msg.contains("expectReply"),
        "message must name expectReply, got: {msg}"
    );
    assert!(
        msg.contains("expectFailure"),
        "message must name expectFailure, got: {msg}"
    );
}

#[test]
fn expect_failure_without_inputs_rejected() {
    let yaml = r#"
routes:
  - id: r1
    from: "direct:start"
    to: "mock:out"
expectFailure: {}
"#;
    let err = err_of(yaml);
    assert!(
        matches!(
            err,
            TestDocError::InvalidExpectFailure(ref msg) if msg.contains("at least one input")
        ),
        "expected InvalidExpectFailure naming input requirement, got: {err:?}"
    );
}

#[test]
fn scenario_document_with_expect_failure_rejected() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let path = dir.path().join("scenario.test.yaml");
    let text = r#"
routeFiles: [routes.yaml]
scenario:
  - sleep:
      duration: 1ms
expectFailure: {}
"#;
    std::fs::write(&path, text).expect("write scenario fixture"); // allow-unwrap
    let err = match crate::commands::test::document::parse_document(&path, text) {
        Ok(_) => panic!("scenario document declaring expectFailure must be rejected"),
        Err(e) => e,
    };
    assert!(
        err.contains("expectFailure"),
        "rejection must name `expectFailure`, got: {err}"
    );
}
