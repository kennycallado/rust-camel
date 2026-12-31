//! RouteDefinition trace-attribute staging contract.
//!
//! A route definition carries optional literal trace attributes; staging
//! validates them through the single camel-api grammar and returns the typed
//! `CamelError::TraceAttribute` error while installing nothing.

use std::collections::BTreeMap;

use camel_api::{CamelError, TraceAttributeError, TraceAttributeValue};
use camel_core::{CamelContext, RouteDefinition};

fn attrs(entries: &[(&str, TraceAttributeValue)]) -> BTreeMap<String, TraceAttributeValue> {
    entries
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect()
}

#[test]
fn route_definition_trace_attributes_roundtrip() {
    let bare = RouteDefinition::new("direct:x", vec![]);
    assert_eq!(bare.trace_attributes(), None);

    let map = attrs(&[("app.tier", TraceAttributeValue::String("gold".into()))]);
    let def = bare.with_trace_attributes(map.clone());

    assert_eq!(def.trace_attributes(), Some(&map));
    assert_eq!(
        def.trace_attributes()
            .and_then(|attributes| attributes.get("app.tier")),
        Some(&TraceAttributeValue::String("gold".into()))
    );
}

#[tokio::test]
async fn staging_rejects_invalid_trace_attribute_and_installs_nothing() {
    let ctx = CamelContext::builder()
        .build()
        .await
        .expect("build the default context");

    let bad = RouteDefinition::new("direct:x", vec![])
        .with_route_id("bad-route")
        .with_trace_attributes(attrs(&[("route_id", TraceAttributeValue::Bool(true))]));

    let err = ctx
        .add_route_definition(bad)
        .await
        .expect_err("reserved key must reject");
    let CamelError::TraceAttribute(e) = err else {
        panic!("expected TraceAttribute, got {err:?}");
    };
    assert_eq!(
        e,
        TraceAttributeError::ReservedKey {
            route_id: "bad-route".into(),
            key: "route_id".into(),
        }
    );

    assert_eq!(
        ctx.runtime_execution_handle()
            .controller_route_count_for_test()
            .await,
        0,
        "a rejected staging must install no route"
    );

    let valid_map = attrs(&[("app.tier", TraceAttributeValue::String("gold".into()))]);
    let good = RouteDefinition::new("direct:x", vec![])
        .with_route_id("good-route")
        .with_trace_attributes(valid_map.clone());
    assert_eq!(
        good.trace_attributes(),
        Some(&valid_map),
        "trace attributes accessor must preserve the declaration"
    );

    ctx.add_route_definition(good)
        .await
        .expect("valid trace attributes must stage");
    assert_eq!(
        ctx.runtime_execution_handle()
            .controller_route_count_for_test()
            .await,
        1
    );
}
