//! Audit regression corpus for Simple TEMPLATE mode (mission359 Task 1.2).
//!
//! `create_expression` now parses literal text + `${}` slots only; predicate
//! grammar stays on `create_predicate`. These tests exercise the public API
//! through `SimpleLanguage`.

use std::sync::Arc;

use camel_language_api::{Body, Exchange, Language, LanguageError, Message, Value};
use camel_language_simple::SimpleLanguage;
use serde_json::json;

fn exchange_with_header(key: &str, val: &str) -> Exchange {
    let mut msg = Message::default();
    msg.set_header(key, Value::String(val.to_string()));
    Exchange::new(msg)
}

fn empty_exchange() -> Exchange {
    Exchange::new(Message::default())
}

#[tokio::test]
async fn template_operator_text_is_literal() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("Got -> ${header.h}").unwrap();
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .unwrap();
    assert_eq!(val, Value::String("Got -> B".to_string()));
}

#[tokio::test]
async fn template_angle_brackets_do_not_parse() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("<order>${header.h}</order>")
        .unwrap();
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .unwrap();
    assert_eq!(val, Value::String("<order>B</order>".to_string()));
}

#[tokio::test]
async fn template_null_word_is_literal() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("value is null: ${header.h}")
        .unwrap();
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .unwrap();
    assert_eq!(val, Value::String("value is null: B".to_string()));
}

#[tokio::test]
async fn template_whitespace_and_number_text() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("${header.h} 3 items").unwrap();
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .unwrap();
    assert_eq!(val, Value::String("B 3 items".to_string()));
}

#[tokio::test]
async fn template_quotes_preserved() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("literal 'quoted' text").unwrap();
    let val = expr.evaluate(&empty_exchange()).await.unwrap();
    assert_eq!(val, Value::String("literal 'quoted' text".to_string()));
}

#[tokio::test]
async fn template_whole_slot_native_number() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("${header.n}").unwrap();
    let mut ex = Exchange::default();
    ex.input.set_header("n", json!(7));
    let val = expr.evaluate(&ex).await.unwrap();
    // A whole `${...}` slot returns the native value; here the header is a
    // JSON number, not a string.
    assert_eq!(val, json!(7));
}

#[tokio::test]
async fn template_whole_slot_native_array() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("${body.items}").unwrap();
    let mut ex = Exchange::default();
    ex.input.body = Body::Json(json!({"items": [1, 2]}));
    let val = expr.evaluate(&ex).await.unwrap();
    assert_eq!(val, json!([1, 2]));
}

#[tokio::test]
async fn template_whole_body_slot_keeps_json_native() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("${body}").unwrap();
    let mut ex = Exchange::default();
    ex.input.body = Body::Json(json!({"a": 1}));
    let val = expr.evaluate(&ex).await.unwrap();
    // A whole `${body}` slot exposes the native body value: `Json` stays
    // structured, never serialized text (language-value-boundary spec).
    assert_eq!(val, json!({"a": 1}));
}

#[tokio::test]
async fn template_unknown_language_fails_at_evaluation() {
    let lang = SimpleLanguage::new();
    // Creation succeeds: an unregistered language is an evaluation-time failure.
    let expr = lang.create_expression("${nosuchlang:x}").unwrap();
    let err = expr.evaluate(&empty_exchange()).await.unwrap_err();
    assert!(matches!(err, LanguageError::EvalError(_)), "got: {err:?}");
}

#[tokio::test]
async fn escaped_env_slot_error_text() {
    let lang =
        SimpleLanguage::with_resolver(Arc::new(|_: &str| -> Option<Arc<dyn Language>> { None }));
    let expr = lang.create_expression("$${env:NAME}").unwrap();
    let err = expr.evaluate(&empty_exchange()).await.unwrap_err();
    assert!(matches!(err, LanguageError::EvalError(_)), "got: {err:?}");
    assert!(
        err.to_string().contains("Language 'env' not found"),
        "unexpected error text: {err}"
    );
}

#[tokio::test]
async fn template_whole_slot_missing_is_null() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("${header.missing}").unwrap();
    let val = expr.evaluate(&empty_exchange()).await.unwrap();
    assert_eq!(val, Value::Null);
}

#[tokio::test]
async fn template_mixed_missing_is_empty() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("prefix-${header.missing}-suffix")
        .unwrap();
    let val = expr.evaluate(&empty_exchange()).await.unwrap();
    assert_eq!(val, Value::String("prefix--suffix".to_string()));
}

#[tokio::test]
async fn predicate_mode_unchanged() {
    let lang = SimpleLanguage::new();
    let pred = lang.create_predicate("${header.type} == 'order'").unwrap();
    assert!(
        pred.matches(&exchange_with_header("type", "order"))
            .await
            .unwrap()
    );

    // A bare non-boolean predicate is a strict type mismatch, not truthiness.
    let bare = lang.create_predicate("${header.h}").unwrap();
    assert!(matches!(
        bare.matches(&exchange_with_header("h", "B")).await,
        Err(LanguageError::TypeMismatch { .. })
    ));
}

#[tokio::test]
async fn expression_does_not_coerce_operators() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("a == b").unwrap();
    let val = expr.evaluate(&empty_exchange()).await.unwrap();
    assert_eq!(val, Value::String("a == b".to_string()));
}

/// Literal texts that contain `$`, `{`, `}` — but no complete `${...}` slot —
/// still compile and render verbatim (rc-84p3k).
#[tokio::test]
async fn template_literal_text_table_renders_verbatim() {
    let cases = [
        "Got $100 from ACME",
        "braces { } stay verbatim",
        "a lone $ sign",
        "cost: $5 {ok}",
        "null true == contains &&",
    ];
    for src in cases {
        let lang = SimpleLanguage::new();
        let expr = lang.create_expression(src).unwrap_or_else(|e| {
            panic!("literal source {src:?} must compile, got: {e}");
        });
        let val = expr.evaluate(&empty_exchange()).await.unwrap();
        assert_eq!(
            val,
            Value::String(src.to_string()),
            "literal source {src:?} must render verbatim"
        );
    }
}

/// Malformed interpolations fail at creation (compile time) with a message
/// naming the construct and its position (rc-84p3k). Offsets are byte offsets
/// in the trimmed source.
#[tokio::test]
async fn template_malformed_interpolation_fails_at_creation() {
    let cases: [(&str, &str); 7] = [
        ("Got ${name", "byte offset 4"),
        ("${header.h} trailing ${", "byte offset 21"),
        ("${header.h} ${", "byte offset 12"),
        ("${", "byte offset 0"),
        ("${body", "byte offset 0"),
        ("${}", "empty interpolation"),
        ("${   }", "empty interpolation"),
    ];
    for (src, fragment) in cases {
        let err = match SimpleLanguage::new().create_expression(src) {
            Ok(_) => panic!("malformed source {src:?} must fail at creation"),
            Err(e) => e,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("parse error"),
            "source {src:?} must be a parse error, got: {msg}"
        );
        assert!(
            msg.contains(fragment),
            "source {src:?} message must contain {fragment:?}, got: {msg}"
        );
    }
}

/// Nested and unbalanced braces inside a slot fail at compile time; the
/// message carries the offending slot source (rc-84p3k). A quoted `${` inside
/// slot content is rejected too — the nested rule has no quote exemption
/// (documented narrowing).
#[tokio::test]
async fn template_nested_or_unbalanced_braces_fail_at_creation() {
    for src in [
        "${${header.a}}",
        "${body{x}",
        "${header.a${b}",
        "${header.a'${'b}",
    ] {
        let err = match SimpleLanguage::new().create_expression(src) {
            Ok(_) => panic!("malformed source {src:?} must fail at creation"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("parse error"),
            "source {src:?} must be a parse error, got: {err}"
        );
    }
}

/// Catch bodies are rendered through the public template seam
/// (`create_expression` -> `parse_template`), not the internal AST. This pins
/// both `exception` lookups and the Display-only rendering (no response body).
#[tokio::test]
async fn exception_lookups_in_catch_context() {
    use camel_api::CamelError;

    let mut ex = Exchange::default();
    ex.set_error(CamelError::HttpOperationFailed {
        method: "GET".to_string(),
        url: "http://svc/api".to_string(),
        status_code: 500,
        status_text: "Internal Server Error".to_string(),
        response_body: Some("SECRET-PAYLOAD-BODY".to_string()),
    });

    let expr = SimpleLanguage::new()
        .create_expression("kind=${exception} msg=${exception.message}")
        .expect("template source must compile");
    let val = expr.evaluate(&ex).await.expect("template must evaluate");
    let rendered = match val {
        Value::String(s) => s,
        other => panic!("expected Value::String, got {other:?}"),
    };
    assert_eq!(
        rendered,
        "kind=HttpOperationFailed: HTTP GET http://svc/api failed: 500 Internal Server Error \
         msg=HTTP GET http://svc/api failed: 500 Internal Server Error"
    );
    assert!(
        !rendered.contains("SECRET-PAYLOAD-BODY"),
        "exception must not leak the HTTP response body"
    );
    assert!(
        !rendered.contains("response_body"),
        "exception must render Display, never Debug"
    );
}

#[tokio::test]
async fn escaped_dollar_brace_renders_literal() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("\\${header.h}")
        .expect("source must compile");
    let val = expr
        .evaluate(&empty_exchange())
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("${header.h}".to_string()));
}

#[tokio::test]
async fn escaped_dollar_brace_never_unclosed_or_slot() {
    let cases = [
        ("\\${", "${"),
        ("\\${}", "${}"),
        ("pre \\${ post", "pre ${ post"),
    ];
    for (src, expected) in cases {
        let expr = SimpleLanguage::new()
            .create_expression(src)
            .unwrap_or_else(|e| panic!("source {src:?} must compile, got: {e}"));
        let val = expr
            .evaluate(&empty_exchange())
            .await
            .unwrap_or_else(|e| panic!("source {src:?} must evaluate, got: {e}"));
        assert_eq!(val, Value::String(expected.to_string()), "source {src:?}");
    }
}

#[tokio::test]
async fn triple_backslash_composes_two_escapes() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("\\\\\\${x")
        .expect("source must compile");
    let val = expr
        .evaluate(&empty_exchange())
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("\\${x".to_string()));
}

#[tokio::test]
async fn four_backslash_two_pairs_then_live_slot() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("\\\\\\\\${header.h}")
        .expect("source must compile");
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("\\\\B".to_string()));
}

#[tokio::test]
async fn lone_backslash_stays_verbatim() {
    let cases = ["\\x", "\\$", "\\{", "a\\ b", "x\\"];
    for src in cases {
        let expr = SimpleLanguage::new()
            .create_expression(src)
            .unwrap_or_else(|e| panic!("source {src:?} must compile, got: {e}"));
        let val = expr
            .evaluate(&empty_exchange())
            .await
            .unwrap_or_else(|e| panic!("source {src:?} must evaluate, got: {e}"));
        assert_eq!(
            val,
            Value::String(src.to_string()),
            "source {src:?} must render verbatim"
        );
    }
}

#[tokio::test]
async fn unclosed_offset_in_trimmed_undecoded_source() {
    let err = match SimpleLanguage::new().create_expression("é\\\\${") {
        Ok(_) => panic!("malformed source must fail at creation"),
        Err(e) => e,
    };
    let msg = err.to_string();
    assert!(
        msg.contains("unclosed interpolation"),
        "message must contain unclosed interpolation, got: {msg}"
    );
    assert!(
        msg.contains("byte offset 4"),
        "message must contain byte offset 4, got: {msg}"
    );
}

#[tokio::test]
async fn double_backslash_collapses_to_one() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("C:\\\\tmp\\\\out")
        .expect("source must compile");
    let val = expr
        .evaluate(&empty_exchange())
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("C:\\tmp\\out".to_string()));
}

#[tokio::test]
async fn dollar_brace_escape_replaces_live_slot() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("\\${header.h}")
        .expect("source must compile");
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("${header.h}".to_string()));
}

#[tokio::test]
async fn doubled_backslash_keeps_slot_live() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("\\\\${header.h}")
        .expect("source must compile");
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("\\B".to_string()));
}

#[tokio::test]
async fn escaped_literal_between_live_slots() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("${header.a} \\${b} ${header.c}")
        .expect("source must compile");
    let mut msg = Message::default();
    msg.set_header("a", Value::String("1".to_string()));
    msg.set_header("c", Value::String("2".to_string()));
    let ex = Exchange::new(msg);
    let val = expr.evaluate(&ex).await.expect("must evaluate");
    assert_eq!(val, Value::String("1 ${b} 2".to_string()));
}

#[tokio::test]
async fn number_word_is_raw_text() {
    let lang = SimpleLanguage::new();
    let expr = lang.create_expression("42").expect("source must compile");
    let val = expr
        .evaluate(&empty_exchange())
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("42".to_string()));
}

#[tokio::test]
async fn double_dollar_is_not_an_escape() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("$${header.h}")
        .expect("source must compile");
    let val = expr
        .evaluate(&exchange_with_header("h", "B"))
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("$B".to_string()));
}

#[tokio::test]
async fn predicate_mode_byte_identical() {
    let lang = SimpleLanguage::new();
    let pred = lang
        .create_predicate("header.x == \"a\\\\b\"")
        .expect("predicate must compile");
    let matched = pred
        .matches(&exchange_with_header("x", "a\\b"))
        .await
        .expect("predicate must evaluate");
    assert!(matched);
}

#[tokio::test]
async fn quoted_escape_is_raw_text() {
    let lang = SimpleLanguage::new();
    let expr = lang
        .create_expression("\"a\\n\"")
        .expect("source must compile");
    let val = expr
        .evaluate(&empty_exchange())
        .await
        .expect("must evaluate");
    assert_eq!(val, Value::String("\"a\\n\"".to_string()));
}

#[tokio::test]
async fn unknown_call_forms_fail_in_template_slots() {
    let lang = SimpleLanguage::new();
    for src in [
        "count=${body.size()}",
        "empty=${body.isEmpty()}",
        "n=${size()}",
        "e=${isEmpty()}",
    ] {
        let err = match lang.create_expression(src) {
            Ok(_) => panic!("source {src:?} must fail at creation"),
            Err(err) => err,
        };
        match err {
            LanguageError::ParseError { reason, .. } => assert!(
                reason.contains("unknown function"),
                "source {src:?} must name unknown function, got: {reason}"
            ),
            other => panic!("source {src:?} must be a parse error, got: {other:?}"),
        }
    }
}

#[tokio::test]
async fn delegate_payload_is_opaque() {
    let _expr = SimpleLanguage::new()
        .create_expression("${rhai:body.size()}")
        .expect("delegate payload must stay opaque");
}
