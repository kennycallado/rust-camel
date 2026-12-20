use super::*;

/// Job `args:` declarations are ordinary document data and compile,
/// while unsupported route assets stay rejected (jobargs Task 3.2).
#[test]
fn job_args_declarations_permitted_and_assets_rejected() {
    let declared = "\
args:
  value:
    required: true
    default: hello
    description: the value to send
execute:
  mode: one-shot
  timeout: 60s
  send:
    to: direct:transform
    body: \"${arg:value}\"
routes:
  - id: job-arg
    from: direct:transform
";
    reject_unsupported_assets(declared, TrailerKind::Job)
        .expect("args declarations are not compile-time assets");

    let err = reject_unsupported_assets(
        "args:\n  value:\n    default: hi\nrouteFiles:\n  - routes/*.yaml\n",
        TrailerKind::Job,
    )
    .expect_err("route-file assets must stay rejected alongside declarations");
    let CompileError::UnsupportedAsset(text) = err else {
        panic!("unexpected error variant");
    };
    assert!(text.contains("routeFiles"), "err: {text}");
}

/// The revised matrix collects TLS document fields, `wasm:` operand
/// URIs stay rejected, and the `wasm` REGISTRY-NAME field is
/// ordinary data (r2embed Task 1.2).
#[test]
fn collection_and_rejection_split_the_revised_matrix() {
    let doc = "\
routes:
  - id: r
    from: timer:t
    steps:
      - to: 'wasm:module.wasm'
    tls:
      cert: certs/tls.crt
security_policy:
  wasm: registry-policy
";
    let err = reject_entry_document_assets(doc, TrailerKind::Route)
        .expect_err("wasm: operands stay rejected");
    let CompileError::UnsupportedAsset(text) = err else {
        panic!("unexpected error variant");
    };
    assert!(text.contains("wasm:module.wasm"), "err: {text}");
    assert!(!text.contains("registry-policy"), "err: {text}");

    let refs = collect_document_assets("app.yaml", doc).expect("collection succeeds");
    assert_eq!(refs.len(), 1, "only the TLS cert is collected: {refs:?}");
    assert_eq!(refs[0].class, "certificate");
    assert_eq!(refs[0].site, "app.yaml");
    assert_eq!(refs[0].context, SubstitutionContext::Literal);
}

/// Config-asset rejection covers every runtime-merged level
/// (review F2): the root table, `[default]`, and each selected
/// profile section — a `[prod.beans]` plugin escapes nothing, while
/// an unselected section never merges and stays permitted — and any
/// `[security.policies.wasm.<name>]` module is rejected by name:
/// security-policy WASM never reaches an artifact in R2.
#[test]
fn config_asset_rejection_covers_profile_sections_and_wasm_policies() {
    let policies: toml::Value =
        toml::from_str("[security.policies.wasm.corp-auth]\npath = \"plugins/authz.wasm\"\n")
            .expect("parse policies config");
    let err = reject_config_assets("Camel.toml", &policies, &[])
        .expect_err("security-policy WASM never reaches an artifact");
    let CompileError::UnsupportedAsset(text) = err else {
        panic!("unexpected error variant");
    };
    assert!(text.contains("corp-auth"), "err: {text}");
    assert!(text.contains("security policy"), "err: {text}");

    let prod_beans: toml::Value =
        toml::from_str("[prod.beans.loader]\nplugin = \"file-loader\"\n").expect("parse");
    assert!(
        reject_config_assets("Camel.toml", &prod_beans, &[]).is_ok(),
        "an unselected profile section never merges at runtime"
    );
    let err = reject_config_assets("Camel.toml", &prod_beans, &["prod".to_string()])
        .expect_err("a selected profile section's bean plugin must fail closed");
    let CompileError::UnsupportedAsset(text) = err else {
        panic!("unexpected error variant");
    };
    assert!(
        text.contains("loader") && text.contains("prod"),
        "err: {text}"
    );

    let default_beans: toml::Value =
        toml::from_str("[default.beans.loader]\nplugin = \"file-loader\"\n").expect("parse");
    let err = reject_config_assets("Camel.toml", &default_beans, &[])
        .expect_err("[default] merges with no selection at all");
    let CompileError::UnsupportedAsset(text) = err else {
        panic!("unexpected error variant");
    };
    assert!(text.contains("loader"), "err: {text}");
}

/// Collect one document or return its named unsupported-asset message.
fn unsupported_asset_message(doc: &str) -> String {
    match collect_document_assets("app.yaml", doc) {
        Ok(refs) => panic!("expected UnsupportedAsset, collected: {refs:?}"),
        Err(CompileError::UnsupportedAsset(message)) => message,
        Err(other) => panic!("unexpected error variant: {other:?}"),
    }
}

/// Every free-form declaration slot collects its static tree with the
/// static directory class and declared path.
#[test]
fn static_collected_from_every_declared_slot() {
    let cases: [(&str, &str, &[&str]); 9] = [
        (
            "route parameters",
            "\
routes:
  - id: r
    from: timer:t
    parameters:
      static_dir: route-www
",
            &["route-www"],
        ),
        (
            "to step parameters",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - to: log:x
        parameters:
          static_dir: to-www
",
            &["to-www"],
        ),
        (
            "wire_tap step parameters",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - wire_tap: log:x
        parameters:
          static_dir: wiretap-www
",
            &["wiretap-www"],
        ),
        (
            "enrich step parameters",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - enrich: log:x
        parameters:
          static_dir: enrich-www
",
            &["enrich-www"],
        ),
        (
            "poll_enrich step parameters",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - poll_enrich: log:x
        parameters:
          static_dir: pollenrich-www
",
            &["pollenrich-www"],
        ),
        (
            "enrich full config parameters",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - enrich:
          uri: log:x
          parameters:
            static_dir: enrich-config-www
",
            &["enrich-config-www"],
        ),
        (
            "REST operation parameters",
            "\
rest:
  operations:
    - method: get
      parameters:
        static_dir: rest-string
    - method: post
      parameters:
        static_dir: [rest-list-a, rest-list-b]
    - method: put
      parameters:
        a:
          static_dir: rest-nested
",
            &["rest-string", "rest-list-a", "rest-list-b", "rest-nested"],
        ),
        (
            "REST response headers",
            "\
rest:
  operations:
    - method: get
      response:
        headers:
          static_dir: rest-header-www
",
            &["rest-header-www"],
        ),
        (
            "marshal and unmarshal config",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - marshal: json
        config:
          static_dir: marshal-www
      - unmarshal: json
        config:
          static_dir: [unmarshal-list-a, unmarshal-list-b]
",
            &["marshal-www", "unmarshal-list-a", "unmarshal-list-b"],
        ),
    ];
    for (name, doc, expected) in cases {
        let refs = match collect_document_assets("app.yaml", doc) {
            Ok(refs) => refs,
            Err(err) => panic!("{name}: collection failed: {err}"),
        };
        assert_eq!(refs.len(), expected.len(), "{name}: {refs:?}");
        for (reference, declared) in refs.iter().zip(expected) {
            assert_eq!(
                reference.class, STATIC_DIR_ASSET_CLASS,
                "{name}: {reference:?}"
            );
            assert_eq!(reference.declared, *declared, "{name}: {reference:?}");
        }
    }
}

/// A `security_policy` config is a string-valued parameters map: one
/// scalar path collects, and a list value is rejected by the string rule
/// at the declaration-map fallback position.
#[test]
fn static_collected_from_security_policy_config_string() {
    let doc = "\
security_policy:
  config:
    static_dir: www
";
    let refs = match collect_document_assets("app.yaml", doc) {
        Ok(refs) => refs,
        Err(err) => panic!("collection failed: {err}"),
    };
    assert_eq!(refs.len(), 1, "refs: {refs:?}");
    assert_eq!(refs[0].class, STATIC_DIR_ASSET_CLASS);
    assert_eq!(refs[0].declared, "www");

    let list_doc = "\
security_policy:
  config:
    static_dir: [a, b]
";
    let message = unsupported_asset_message(list_doc);
    assert!(
        message.contains("a string-valued parameters map takes a single path string"),
        "message must name the string rule: {message}"
    );
    assert!(
        message.contains("non-free-form mapping"),
        "message must name the declaration-map fallback position: {message}"
    );
}

/// Opaque payload positions ignore a `static_dir` key: no collection and
/// no rejection.
#[test]
fn static_skipped_in_every_opaque_position() {
    let cases: [(&str, &str); 12] = [
        (
            "set_header value",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_header:
          key: k
          value:
            static_dir: w
",
        ),
        (
            "set_property value",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_property:
          name: n
          value:
            static_dir: w
",
        ),
        (
            "set_body value mapping",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_body:
          value:
            static_dir: w
",
        ),
        (
            "set_body sequence literal",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_body:
          - static_dir: w
",
        ),
        (
            "transform value mapping",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - transform:
          value:
            static_dir: w
",
        ),
        (
            "throw data",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - throw:
          code: c
          data:
            static_dir: w
",
        ),
        (
            "REST operation request_schema",
            "\
rest:
  operations:
    - method: get
      request_schema:
        static_dir: w
",
        ),
        (
            "REST response schema",
            "\
rest:
  operations:
    - method: get
      response:
        schema:
          static_dir: w
",
        ),
        (
            "unmarshal schema",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - unmarshal: json
        schema:
          static_dir: w
",
        ),
        (
            "MCP tool input_schema",
            "\
mcp:
  tools:
    - name: t
      input_schema:
        static_dir: w
",
        ),
        (
            "job execute send body",
            "\
execute:
  send:
    to: direct:t
    body:
      static_dir: w
",
        ),
        (
            "job execute send headers",
            "\
execute:
  send:
    to: direct:t
    headers:
      static_dir: w
",
        ),
    ];
    for (name, doc) in cases {
        let refs = match collect_document_assets("app.yaml", doc) {
            Ok(refs) => refs,
            Err(err) => panic!("{name}: opaque position must not reject: {err}"),
        };
        assert!(refs.is_empty(), "{name}: {refs:?}");
    }
}

/// Opaque payload is sticky: a declaration-shaped mapping nested inside
/// an opaque value is never reclassified as a declaration slot.
#[test]
fn static_stays_opaque_through_nested_declarations() {
    let doc = "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_header:
          key: k
          value:
            x:
              to: 'log:y'
              parameters:
                static_dir: w
";
    let refs = match collect_document_assets("app.yaml", doc) {
        Ok(refs) => refs,
        Err(err) => panic!("nested opaque value must not reject: {err}"),
    };
    assert!(refs.is_empty(), "refs: {refs:?}");
}

/// JSON-map declaration slots still pass every path through `checked`:
/// absolute paths and dynamic placeholders are named rejections.
#[test]
fn static_json_slot_paths_pass_checked() {
    let absolute = "\
rest:
  operations:
    - method: get
      parameters:
        static_dir: /abs/www
";
    let message = unsupported_asset_message(absolute);
    assert!(
        message.contains("absolute path"),
        "message must name the absolute-path rejection: {message}"
    );

    let dynamic = "\
routes:
  - id: r
    from: timer:t
    steps:
      - marshal: json
        config:
          static_dir: \"${env:TREE}\"
";
    let message = unsupported_asset_message(dynamic);
    assert!(
        message.contains("dynamic placeholder"),
        "message must name the dynamic-placeholder rejection: {message}"
    );
}

/// Job `args:` keys are argument names, not asset positions.
#[test]
fn static_skipped_for_job_argument_name() {
    let doc = "\
args:
  static_dir:
    default: www
";
    let refs = match collect_document_assets("app.yaml", doc) {
        Ok(refs) => refs,
        Err(err) => panic!("job argument name must not reject: {err}"),
    };
    assert!(refs.is_empty(), "refs: {refs:?}");
}

/// Every denied position rejects a `static_dir`/`staticDir` key with
/// `UnsupportedAsset` naming the authored key.
#[test]
fn static_rejected_at_every_denied_position() {
    let cases: [(&str, &str, &str, Option<&str>); 14] = [
        ("document level", "static_dir: www\n", "static_dir", None),
        (
            "route field",
            "\
routes:
  - id: r
    from: timer:t
    staticDir: www
",
            "staticDir",
            None,
        ),
        (
            "step field",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - to: log:x
        static_dir: www
",
            "static_dir",
            None,
        ),
        (
            "bare set_body object",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_body:
          static_dir: www
",
            "static_dir",
            None,
        ),
        (
            "bare transform object",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - transform:
          static_dir: www
",
            "static_dir",
            None,
        ),
        (
            "tls block",
            "\
tls:
  static_dir: www
",
            "static_dir",
            None,
        ),
        (
            "rest direct field",
            "\
rest:
  path: /api
  operations: []
  static_dir: w
",
            "static_dir",
            None,
        ),
        (
            "template definition direct field",
            "\
templates:
  - id: t
    parameters:
      - name: n
    static_dir: w
",
            "static_dir",
            None,
        ),
        (
            "MCP tool direct field",
            "\
mcp:
  tools:
    - name: t
      input_schema:
        type: object
      static_dir: w
",
            "static_dir",
            None,
        ),
        (
            "templated route parameters",
            "\
templated_routes:
  - route_template_ref: t
    parameters:
      static_dir: w
",
            "static_dir",
            Some("templated route parameters"),
        ),
        (
            "http_error_mapping direct field",
            "\
rest:
  path: /api
  http_error_mapping:
    codes:
      a: 1
    kinds:
      b: 2
    static_dir: w
",
            "static_dir",
            None,
        ),
        (
            "security_policy permission context headers",
            "\
security_policy:
  permission:
    required: true
    context:
      headers:
        static_dir: w
",
            "static_dir",
            None,
        ),
        (
            "nested mapping inside route string-map entry",
            "\
routes:
  - id: r
    from: timer:t
    parameters:
      a:
        static_dir: w
",
            "static_dir",
            None,
        ),
        (
            "nested mapping inside bare set_body object",
            "\
routes:
  - id: r
    from: timer:t
    steps:
      - set_body:
          x:
            static_dir: w
",
            "static_dir",
            Some("set_body value-source object"),
        ),
    ];
    for (name, doc, key, expected_fragment) in cases {
        let message = unsupported_asset_message(doc);
        let quoted = format!("'{key}'");
        assert!(
            message.contains(&quoted),
            "{name}: message must name the authored key {quoted}: {message}"
        );
        if let Some(expected) = expected_fragment {
            assert!(
                message.contains(expected),
                "{name}: message must contain {expected}: {message}"
            );
        }
    }
}

/// The denied-position diagnostic names the quoted key, the static
/// directory class, the denied position, the permitted shape, and a valid
/// authoring example.
#[test]
fn static_denied_message_names_key_class_shape_example() {
    let message = unsupported_asset_message("static_dir: www\n");
    assert!(message.contains("'static_dir'"), "message: {message}");
    assert!(message.contains("static directory"), "message: {message}");
    assert!(message.contains("document level"), "message: {message}");
    assert!(message.contains("parameters"), "message: {message}");
    assert!(message.contains("static_dir: www"), "message: {message}");
}

/// A list value in a string-valued parameters map is rejected by the
/// single-path-string rule at both step and route declaration positions.
#[test]
fn static_string_map_list_value_rejected() {
    let step_doc = "\
routes:
  - id: r
    from: timer:t
    steps:
      - to: log:x
        parameters:
          static_dir: [a, b]
";
    let message = unsupported_asset_message(step_doc);
    assert!(
        message.contains("single path string"),
        "step string-map message must name the string-value rule: {message}"
    );

    let route_doc = "\
routes:
  - id: r
    from: timer:t
    parameters:
      static_dir: [a, b]
";
    let message = unsupported_asset_message(route_doc);
    assert!(
        message.contains("single path string"),
        "route string-map message must name the string-value rule: {message}"
    );
}
