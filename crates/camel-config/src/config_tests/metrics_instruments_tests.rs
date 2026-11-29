use camel_api::config_instruments::{
    ConfigInstrumentError, ConfigInstrumentKind, ConfigInstrumentSpec, ConfigLabelSpec, MetricUnit,
};

use super::*;

fn write_temp_config(contents: &str) -> tempfile::NamedTempFile {
    use std::io::Write;
    let mut f = tempfile::NamedTempFile::new().expect("temp file");
    f.write_all(contents.as_bytes()).expect("write config");
    f
}

fn path(file: &tempfile::NamedTempFile) -> &str {
    file.path().to_str().expect("utf-8 temp path")
}

fn counter(name: &str) -> ConfigInstrumentSpec {
    ConfigInstrumentSpec {
        name: name.to_string(),
        kind: ConfigInstrumentKind::Counter,
        unit: MetricUnit::One,
        labels: Vec::new(),
        buckets: None,
    }
}

fn config_with_instruments(instruments: Vec<ConfigInstrumentSpec>) -> CamelConfig {
    let mut config = CamelConfig::default();
    config.observability.metrics.instruments = instruments;
    config
}

fn config_instrument_error(err: &CamelError) -> &ConfigInstrumentError {
    match err {
        CamelError::ConfigInstrument(inner) => inner,
        other => panic!("expected CamelError::ConfigInstrument, got {other:?}"),
    }
}

#[test]
fn metrics_instruments_table_loads() {
    let file = write_temp_config(
        r#"
[[observability.metrics.instruments]]
name = "app_orders"
kind = "counter"
unit = "1"
"#,
    );

    let config = CamelConfig::from_file(path(&file)).expect("the instruments table must load");
    let declared = config
        .metrics_instruments()
        .expect("the loaded table must validate");
    assert_eq!(declared.len(), 1);
    assert_eq!(declared[0].name(), "app_orders");
}

#[test]
fn config_instrument_declares_a_counter_with_a_closed_set() {
    let file = write_temp_config(
        r#"
[[observability.metrics.instruments]]
name = "app_orders"
kind = "counter"
unit = "1"
labels = [{ name = "channel", values = ["web", "mobile"] }]
"#,
    );

    let config = CamelConfig::from_file(path(&file)).expect("the counter declaration must load");
    let declared = config
        .metrics_instruments()
        .expect("the declaration must validate");

    assert_eq!(declared.len(), 1);
    let counter = &declared[0];
    assert_eq!(counter.kind(), ConfigInstrumentKind::Counter);
    assert_eq!(counter.unit(), MetricUnit::One);
    assert_eq!(
        counter.label_values("channel"),
        Some(&["web".to_string(), "mobile".to_string()][..]),
        "the declared value set must round-trip"
    );
}

#[test]
fn config_instrument_declares_a_histogram_with_buckets() {
    let file = write_temp_config(
        r#"
[[observability.metrics.instruments]]
name = "app_order_value"
kind = "histogram"
unit = "bytes"
buckets = [1024.0, 10240.0, 102400.0]
"#,
    );

    let config = CamelConfig::from_file(path(&file)).expect("the histogram declaration must load");
    let declared = config
        .metrics_instruments()
        .expect("the declaration must validate");

    assert_eq!(declared.len(), 1);
    let histogram = &declared[0];
    assert_eq!(histogram.kind(), ConfigInstrumentKind::Histogram);
    assert_eq!(
        histogram.buckets(),
        Some(&[1024.0, 10240.0, 102400.0][..]),
        "declared buckets must survive resolution"
    );
    assert_eq!(histogram.unit().otel_unit(), "By");
}

#[test]
fn name_must_use_the_app_prefix_and_must_not_carry_a_unit_suffix() {
    for name in ["orders", "app_Orders"] {
        let err = config_with_instruments(vec![counter(name)])
            .validate()
            .expect_err("a name outside the grammar must be rejected");
        assert_eq!(
            config_instrument_error(&err),
            &ConfigInstrumentError::InvalidName {
                name: name.to_string()
            },
            "name {name:?} must be rejected as invalid"
        );
    }

    for (name, suffix) in [
        ("app_orders_seconds", "_seconds"),
        ("app_orders_bytes", "_bytes"),
        ("app_orders_total", "_total"),
    ] {
        let err = config_with_instruments(vec![counter(name)])
            .validate()
            .expect_err("a generated suffix must be rejected");
        assert_eq!(
            config_instrument_error(&err),
            &ConfigInstrumentError::GeneratedNameSuffix {
                name: name.to_string(),
                suffix: suffix.to_string(),
            },
            "name {name:?} must be rejected for the generated suffix"
        );
    }
}

#[test]
fn duplicate_name_is_a_load_error() {
    let err = config_with_instruments(vec![counter("app_orders"), counter("app_orders")])
        .validate()
        .expect_err("a duplicate name must be rejected");

    assert_eq!(
        config_instrument_error(&err),
        &ConfigInstrumentError::DuplicateName {
            name: "app_orders".to_string()
        }
    );
}

#[test]
fn label_set_and_bucket_caps_are_enforced() {
    let six_labels = ConfigInstrumentSpec {
        labels: (0..6)
            .map(|index| ConfigLabelSpec {
                name: format!("label_{index}"),
                values: vec!["web".to_string()],
            })
            .collect(),
        ..counter("app_orders")
    };
    let err = config_with_instruments(vec![six_labels])
        .validate()
        .expect_err("six labels must exceed the cap");
    assert_eq!(
        config_instrument_error(&err),
        &ConfigInstrumentError::TooManyLabels {
            instrument: "app_orders".to_string(),
            count: 6,
            max: 5,
        }
    );

    let wide_label = ConfigInstrumentSpec {
        labels: vec![ConfigLabelSpec {
            name: "channel".to_string(),
            values: (0..33).map(|index| format!("v{index}")).collect(),
        }],
        ..counter("app_orders")
    };
    let err = config_with_instruments(vec![wide_label])
        .validate()
        .expect_err("33 values must exceed the cap");
    assert_eq!(
        config_instrument_error(&err),
        &ConfigInstrumentError::TooManyValues {
            instrument: "app_orders".to_string(),
            label: "channel".to_string(),
            count: 33,
            max: 32,
        }
    );

    let too_many_boundaries = ConfigInstrumentSpec {
        kind: ConfigInstrumentKind::Histogram,
        buckets: Some((1..=21).map(f64::from).collect()),
        ..counter("app_orders")
    };
    let err = config_with_instruments(vec![too_many_boundaries])
        .validate()
        .expect_err("21 boundaries must exceed the cap");
    assert_eq!(
        config_instrument_error(&err),
        &ConfigInstrumentError::TooManyBuckets {
            instrument: "app_orders".to_string(),
            count: 21,
            max: 20,
        }
    );
}

#[tokio::test]
async fn configure_context_declares_instruments_into_the_handle() {
    let config = config_with_instruments(vec![counter("app_orders")]);

    let ctx = CamelConfig::configure_context(&config)
        .await
        .expect("the context must configure");

    assert!(
        ctx.metrics().declared_instrument("app_orders").is_some(),
        "configure_context must declare the configured instrument on the metrics handle"
    );
}

#[tokio::test]
async fn configure_context_rejects_invalid_instruments_before_building_services() {
    let config = config_with_instruments(vec![counter("app_orders"), counter("app_orders")]);

    let err = match CamelConfig::configure_context(&config).await {
        Ok(_) => panic!("configure_context must fail before building services"),
        Err(err) => err,
    };

    assert_eq!(
        config_instrument_error(&err),
        &ConfigInstrumentError::DuplicateName {
            name: "app_orders".to_string()
        },
        "the declaration rule must fail at the top of configure_context"
    );
}

#[test]
fn from_file_rejects_invalid_instruments_with_the_named_message() {
    let file = write_temp_config(
        r#"
[[observability.metrics.instruments]]
name = "app_orders"
kind = "counter"
unit = "1"
buckets = [1.0, 2.0]
"#,
    );

    let err = CamelConfig::from_file(path(&file)).expect_err("a counter cannot declare buckets");
    let msg = err.to_string();
    assert!(
        msg.contains("app_orders"),
        "the message must name the instrument: {msg}"
    );
    assert!(
        msg.contains("bucket"),
        "the message must name the bucket rule: {msg}"
    );
}
