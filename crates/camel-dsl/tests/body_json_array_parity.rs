//! YAML `split` with `expression: body_json_array` parity: string array
//! elements arrive as raw text fragments, non-string elements stay JSON.
//!
//! Exercises the compiled splitter chain (`parse_yaml` -> `BuilderStep::Split`
//! -> `SplitSource::Sync`), so the `element_body` typing is pinned at the
//! production seam rather than through a direct helper call.
//!
//! bd rc-xj1b1 AC2 / openspec change split-element-typing (task 2.1).

use camel_api::splitter::SplitSource;
use camel_api::{Body, Exchange, Message};
use camel_core::route::BuilderStep;
use camel_dsl::parse_yaml;
use serde_json::json;

#[test]
fn yaml_body_json_array_string_elements_arrive_as_raw_text_fragments() {
    let routes = parse_yaml(
        r#"
routes:
  - id: "bja-parity"
    from: "direct:start"
    steps:
      - split:
          expression: body_json_array
          steps:
            - to: "mock:out"
"#,
    )
    .expect("YAML must parse + compile");
    let route = &routes[0];
    let config = match &route.steps()[0] {
        BuilderStep::Split { config, .. } => config,
        other => panic!("expected BuilderStep::Split, got: {other:?}"),
    };
    let SplitSource::Sync(f) = &config.expression else {
        panic!("body_json_array must compile to the sync splitter");
    };
    let exchange = Exchange::new(Message::new(Body::Json(json!(["raw-a", 42]))));
    let fragments = f(&exchange).expect("split succeeds");
    assert_eq!(fragments.len(), 2, "expected exactly two fragments");
    assert!(
        matches!(&fragments[0].input.body, Body::Text(s) if s == "raw-a"),
        "string element must arrive as raw text, got: {:?}",
        fragments[0].input.body
    );
    assert!(
        matches!(&fragments[1].input.body, Body::Json(v) if *v == json!(42)),
        "non-string element must stay JSON, got: {:?}",
        fragments[1].input.body
    );
}
