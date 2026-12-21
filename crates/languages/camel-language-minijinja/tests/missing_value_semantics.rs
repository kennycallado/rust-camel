//! Mission 471: pin MiniJinja's strict-undefined missing-value contracts.
//!
//! The engine sets `UndefinedBehavior::Strict`, so an absent variable is a
//! render error rather than an empty string. The tests below pin that
//! behavior plus the two `default`-style opt-outs that keep working under it.

use camel_language_api::{Exchange, Language, Message, Value};
use camel_language_minijinja::MinijinjaLanguage;

/// Empty exchange: no `missing` header is set, so the path is undefined.
fn empty_exchange() -> Exchange {
    Exchange::new(Message::default())
}

/// Assert a render failure whose redacted kind text names the undefined value,
/// returning the error for callers that compare two undefined paths.
fn assert_undefined_render_error(
    result: Result<Value, camel_language_api::LanguageError>,
) -> camel_language_api::LanguageError {
    let err = result.expect_err("strict undefined must fail the render");
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("undefined") || msg.contains("missing"),
        "error must reference the undefined value: {msg}"
    );
    err
}

#[tokio::test]
async fn missing_interpolation_fails_the_render() {
    let expr = MinijinjaLanguage::default()
        .create_expression(r#"{% autoescape "none" %}x{{ headers.missing }}x{% endautoescape %}"#)
        .expect("template must compile");
    let ex = empty_exchange();

    let _ = assert_undefined_render_error(expr.evaluate(&ex).await);
}

#[tokio::test]
async fn missing_conditional_fails_the_render() {
    let expr = MinijinjaLanguage::default()
        .create_expression(
            r#"{% autoescape "none" %}{% if headers.missing %}y{% endif %}{% endautoescape %}"#,
        )
        .expect("template must compile");
    let ex = empty_exchange();

    let _ = assert_undefined_render_error(expr.evaluate(&ex).await);
}

/// `| default('')` is the documented way to opt out of strict undefined for a
/// single interpolation. Verified empirically against minijinja 2.24.0
/// (pinned in `Cargo.lock`): the empty-string fallback renders as `[]`
/// (no stray whitespace).
#[tokio::test]
async fn minijinja_default_filter_opt_out_renders() {
    let expr = MinijinjaLanguage::default()
        .create_expression(
            r#"{% autoescape "none" %}[{{ headers.missing | default('') }}]{% endautoescape %}"#,
        )
        .expect("template must compile");
    let ex = empty_exchange();

    let rendered = expr.evaluate(&ex).await.expect("default filter renders");
    assert_eq!(rendered, Value::String("[]".to_string()));
}

/// `is defined` guards the read without touching the value, so the `else`
/// branch renders instead of failing. Verified empirically.
#[tokio::test]
async fn minijinja_defined_test_opt_out_renders() {
    let expr = MinijinjaLanguage::default()
        .create_expression(
            r#"{% autoescape "none" %}{% if headers.missing is defined %}yes{% else %}no{% endif %}{% endautoescape %}"#,
        )
        .expect("template must compile");
    let ex = empty_exchange();

    let rendered = expr.evaluate(&ex).await.expect("defined test renders");
    assert_eq!(rendered, Value::String("no".to_string()));
}

#[tokio::test]
async fn properties_alias_matches_exchange_property() {
    let mut ex = Exchange::new(Message::default());
    ex.set_property("k", "v");

    let properties_expr = MinijinjaLanguage::default()
        .create_expression(r#"{% autoescape "none" %}{{ properties.k }}{% endautoescape %}"#)
        .expect("template must compile");
    let exchange_property_expr = MinijinjaLanguage::default()
        .create_expression(r#"{% autoescape "none" %}{{ exchangeProperty.k }}{% endautoescape %}"#)
        .expect("template must compile");

    let rendered_properties = properties_expr
        .evaluate(&ex)
        .await
        .expect("properties.k must resolve from exchange properties");
    let rendered_exchange_property = exchange_property_expr
        .evaluate(&ex)
        .await
        .expect("exchangeProperty.k must resolve from exchange properties");

    assert_eq!(rendered_properties, Value::String("v".to_string()));
    assert_eq!(rendered_exchange_property, Value::String("v".to_string()));
}

#[tokio::test]
async fn properties_alias_missing_key_is_strict_undefined() {
    let properties_expr = MinijinjaLanguage::default()
        .create_expression(r#"{% autoescape "none" %}{{ properties.missing }}{% endautoescape %}"#)
        .expect("template must compile");
    let exchange_property_expr = MinijinjaLanguage::default()
        .create_expression(
            r#"{% autoescape "none" %}{{ exchangeProperty.missing }}{% endautoescape %}"#,
        )
        .expect("template must compile");
    let ex = empty_exchange();

    let err_properties = assert_undefined_render_error(properties_expr.evaluate(&ex).await);
    let err_exchange = assert_undefined_render_error(exchange_property_expr.evaluate(&ex).await);

    assert_eq!(err_properties.to_string(), err_exchange.to_string());
}
