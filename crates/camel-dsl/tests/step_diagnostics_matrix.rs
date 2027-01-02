//! Pinned baselines for the `dsl-step-inner-diagnostics` behavior matrix.
//!
//! Every literal below was captured from TODAY's parser before any
//! diagnostics wiring (Task 1.1). The `matrix_baselines_captured` test
//! asserts exact equality so nothing is lost; Tasks 1.3/1.4 wire the seams
//! and Task 1.7 flips the eligible cases to their suffixed expectations.

use camel_api::CamelError;
use camel_api::stream_cache::DEFAULT_STREAM_CACHE_THRESHOLD;
use camel_dsl::SecurityCompileContext;
use camel_dsl::discovery::{DiscoveryError, discover_routes_with_threshold_security_and_env};
use camel_dsl::json::{parse_json, parse_json_routes_with_env, parse_json_to_declarative};
use camel_dsl::yaml::{
    RoutesEnvError, load_from_file_with_env, parse_routes_with_env, parse_yaml,
    parse_yaml_to_declarative,
};
use std::sync::{Arc, Mutex};

use camel_api::template::{
    RouteTemplateSpec, TemplateParamType, TemplateParameterSpec, TemplatedRouteSpec,
};
use camel_dsl::materialize_template;

// ---------------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------------

/// `script` step with unknown field `lang` (eligible).
const YAML_SCRIPT_UNKNOWN_LANG: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: rhai\n";
/// `script: 42` scalar payload (eligible).
const YAML_SCRIPT_SCALAR_42: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script: 42\n";
/// `script: [{}]` list payload (eligible).
const YAML_SCRIPT_LIST: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script: [{}]\n";
/// `throttle: {}` missing required `max_requests` (eligible).
const YAML_THROTTLE_EMPTY: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - throttle: {}\n";
/// `throttle.max_requests: "x"` wrong type (eligible).
const YAML_THROTTLE_WRONG_TYPE: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - throttle:\n          max_requests: \"x\"\n";
/// Bad `script` step plus a valid sibling `to` step (eligible).
const YAML_SCRIPT_PLUS_VALID_SIBLING: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: rhai\n      - to: mock:out\n";
/// Filter candidate with an unknown field and NO nested steps (eligible control).
const YAML_FILTER_CONTROL_NO_STEPS: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - filter:\n          simple: \"${body}\"\n          bogus_flag: true\n";
/// Filter candidate with the same unknown field AND non-empty `filter.steps` (blocked).
const YAML_FILTER_CANDIDATE_WITH_STEPS: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - filter:\n          simple: \"${body}\"\n          bogus_flag: true\n          steps:\n            - to: log:info\n";
/// Nested failure: bad `script` inside `loop.steps` (blocked).
const YAML_NESTED_LOOP_BAD_SCRIPT: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - loop:\n          count: 2\n          steps:\n            - script:\n                lang: rhai\n";
/// Route 0 bad script, route 1 `sequential: "not-a-bool"` (blocked).
const YAML_SEQUENTIAL_NOT_BOOL_SECOND_ROUTE: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: rhai\n  - id: r2\n    from: direct:other\n    sequential: \"not-a-bool\"\n";
/// Lossy duplicate-key step followed by malformed `script` (blocked).
const YAML_DUPLICATE_KEY_THEN_BAD_SCRIPT: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - to: direct:a\n        to: direct:b\n      - script:\n          lang: rhai\n";
/// Unknown step key `step_typo` (blocked).
const YAML_UNKNOWN_STEP_KEY: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - step_typo:\n          x: 1\n";
/// Authored `response_marshal` skip-arm key (blocked).
const YAML_AUTHORED_RESPONSE_MARSHAL: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - response_marshal: direct:a\n";
/// Scalar step `- 42` (blocked).
const YAML_SCALAR_STEP: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - 42\n";
/// Non-renderable `circuit_breaker.fallback` bad step followed by malformed main step (blocked).
const YAML_CIRCUIT_BREAKER_FALLBACK_THEN_BAD_MAIN: &str = "routes:\n  - id: r1\n    from: direct:start\n    circuit_breaker:\n      fallback:\n        - script:\n            lang: rhai\n    steps:\n      - script:\n          lang: rhai\n";
/// `script: {source: "1"}` without language — fails at lowering (unchanged).
const YAML_SCRIPT_SOURCE_WITHOUT_LANGUAGE: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          source: \"1\"\n";
/// Mixed positional/mapping routes (YAML positional first route).
const YAML_MIXED_POSITIONAL_MAPPING_ROUTES: &str = "routes:\n  - [r1, direct:start]\n  - id: r2\n    from: direct:other\n    steps:\n      - script:\n          lang: rhai\n";

/// Valid route (corpus accept).
const YAML_CORPUS_VALID: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - to: log:info\n";
/// Positional step sequence (corpus accept).
const YAML_CORPUS_POSITIONAL_STEPS: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - [direct:b]\n";
/// `loop: 3` shorthand (corpus accept).
const YAML_CORPUS_LOOP_3: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - loop: 3\n";
/// `loop: {count: 2}` (corpus accept).
const YAML_CORPUS_LOOP_COUNT_2: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - loop:\n          count: 2\n";
/// `delay: 3` (corpus accept).
const YAML_CORPUS_DELAY_3: &str =
    "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - delay: 3\n";

/// Quiet YAML fixture (same malformed script doc).
const QUIET_YAML_DOC: &str = YAML_SCRIPT_UNKNOWN_LANG;

const JSON_SCRIPT_UNKNOWN_LANG: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":{"lang":"rhai"}}]}]}"#;
const JSON_SCRIPT_SCALAR_42: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":42}]}]}"#;
const JSON_THROTTLE_EMPTY: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"throttle":{}}]}]}"#;
const JSON_THROTTLE_WRONG_TYPE: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"throttle":{"max_requests":"x"}}]}]}"#;
const JSON_DUPLICATE_ROUTE_ID: &str = r#"{"routes":[{"id":"a","id":"b"}]}"#;
const JSON_MIXED_POSITIONAL_MAPPING_ROUTES: &str = r#"{"routes":[["r1","direct:start"],{"id":"r2","from":"direct:other","steps":[{"script":{"lang":"rhai"}}]}]}"#;
const JSON_CORPUS_VALID: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"to":"log:info"}]}]}"#;
const JSON_CORPUS_POSITIONAL_STEPS: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[["direct:b"]]}]}"#;
const JSON_CORPUS_LOOP_3: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"loop":3}]}]}"#;
const JSON_CORPUS_LOOP_COUNT_2: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"loop":{"count":2}}]}]}"#;
const JSON_CORPUS_DELAY_3: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"delay":3}]}]}"#;

/// Quiet JSON fixture (same malformed script doc).
const QUIET_JSON_DOC: &str = JSON_SCRIPT_UNKNOWN_LANG;

// ---------------------------------------------------------------------------
// Captured baselines (TODAY's parser)
// ---------------------------------------------------------------------------

const BASELINE_OPAQUE_YAML_STEPS: &str = "Route error: YAML DSL error: YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 5 column 7";
const BASELINE_OPAQUE_YAML_CB_FALLBACK: &str = "Route error: YAML DSL error: YAML parse error: routes[0].circuit_breaker.fallback: data did not match any variant of untagged enum RouteDslStep at line 6 column 9";
const BASELINE_YAML_MIXED_POSITIONAL: &str = "Route error: YAML DSL error: YAML parse error: routes[0]: type mismatch: expected mapping, found sequence at line 2 column 5";
const BASELINE_YAML_LOWERING: &str =
    "Route error: YAML DSL error: script: `language` and `source` must be set together";

const BASELINE_OPAQUE_JSON_UNKNOWN_LANG: &str = "Route error: JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 80";
const BASELINE_JSON_SCALAR_42: &str = "Route error: JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 67";
const BASELINE_JSON_THROTTLE_EMPTY: &str = "Route error: JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 69";
const BASELINE_JSON_THROTTLE_WRONG_TYPE: &str = "Route error: JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 87";
const BASELINE_JSON_DUPLICATE_FIELD: &str =
    "Route error: JSON DSL error: JSON parse error: duplicate field `id` at line 1 column 25";
const BASELINE_JSON_MIXED_POSITIONAL: &str = "Route error: JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 102";

/// In-crate quiet module baselines (asserted from yaml.rs / json.rs).
const BASELINE_QUIET_YAML_MESSAGE: &str = BASELINE_OPAQUE_YAML_STEPS;
const BASELINE_QUIET_JSON_MESSAGE: &str = "Route error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 80";

// Suffixes appended by the Task 1.3 YAML seam wiring (SourceAuthored).
const SUFFIX_SCRIPT_UNKNOWN_LANG: &str = " — step key `script` rejected: unknown field `lang`";
const SUFFIX_SCRIPT_SCALAR_42: &str =
    " — step key `script` rejected: invalid type: integer, expected map";
const SUFFIX_SCRIPT_LIST: &str =
    " — step key `script` rejected: invalid type: sequence, expected map";
const SUFFIX_THROTTLE_EMPTY: &str = " — step key `throttle` rejected: missing field `max_requests`";
const SUFFIX_THROTTLE_WRONG_TYPE: &str =
    " — step key `throttle` rejected: invalid type: string, expected integer";
const SUFFIX_FILTER_CONTROL: &str = " — step key `filter` rejected: unknown field `bogus_flag`";

// Suffixes appended by the Task 1.4 JSON seam wiring (SourceAuthored).
const SUFFIX_JSON_SCRIPT_UNKNOWN_LANG: &str = SUFFIX_SCRIPT_UNKNOWN_LANG;
const SUFFIX_JSON_SCRIPT_SCALAR_42: &str = " — step key `script` rejected: invalid type: integer";
const SUFFIX_JSON_THROTTLE_EMPTY: &str =
    " — step key `throttle` rejected: missing field `max_requests`";
const SUFFIX_JSON_THROTTLE_WRONG_TYPE: &str =
    " — step key `throttle` rejected: invalid type: string";

const BASELINE_YAML_VALID_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [To(ToStepDef { uri: "log:info" })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_JSON_VALID_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [To(ToStepDef { uri: "log:info" })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_YAML_POSITIONAL_STEPS_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [To(ToStepDef { uri: "direct:b" })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_JSON_POSITIONAL_STEPS_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [To(ToStepDef { uri: "direct:b" })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_YAML_LOOP_3_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [Loop(LoopStepDef { count: Some(3), while_predicate: None, steps: [], max_iterations: None })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_JSON_LOOP_3_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [Loop(LoopStepDef { count: Some(3), while_predicate: None, steps: [], max_iterations: None })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_YAML_LOOP_COUNT_2_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [Loop(LoopStepDef { count: Some(2), while_predicate: None, steps: [], max_iterations: None })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_JSON_LOOP_COUNT_2_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [Loop(LoopStepDef { count: Some(2), while_predicate: None, steps: [], max_iterations: None })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_YAML_DELAY_3_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [Delay(DelayStepDef { delay_ms: 3, dynamic_header: None })], http_error_mapping: None, trace_attributes: None }]"#;
const BASELINE_JSON_DELAY_3_AST: &str = r#"[DeclarativeRoute { from: "direct:start", route_id: "r1", auto_startup: true, startup_order: 1000, concurrency: None, error_handler: None, circuit_breaker: None, security_policy: None, unit_of_work: None, steps: [Delay(DelayStepDef { delay_ms: 3, dynamic_header: None })], http_error_mapping: None, trace_attributes: None }]"#;

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn yaml_error(doc: &str) -> String {
    parse_yaml(doc)
        .err()
        .expect("expected YAML parse error")
        .to_string()
}

fn json_error(doc: &str) -> String {
    parse_json(doc)
        .err()
        .expect("expected JSON parse error")
        .to_string()
}

#[test]
fn matrix_baselines_captured() {
    // --- BLOCKED fixtures (today's opaque/parse messages) ---
    assert_eq!(
        yaml_error(YAML_NESTED_LOOP_BAD_SCRIPT),
        BASELINE_OPAQUE_YAML_STEPS
    );
    assert_eq!(
        yaml_error(YAML_FILTER_CANDIDATE_WITH_STEPS),
        BASELINE_OPAQUE_YAML_STEPS
    );
    assert_eq!(
        yaml_error(YAML_FILTER_CONTROL_NO_STEPS),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_FILTER_CONTROL}")
    );
    assert_eq!(
        yaml_error(YAML_SEQUENTIAL_NOT_BOOL_SECOND_ROUTE),
        BASELINE_OPAQUE_YAML_STEPS
    );
    assert_eq!(
        yaml_error(YAML_DUPLICATE_KEY_THEN_BAD_SCRIPT),
        BASELINE_OPAQUE_YAML_STEPS
    );
    assert_eq!(
        yaml_error(YAML_UNKNOWN_STEP_KEY),
        BASELINE_OPAQUE_YAML_STEPS
    );
    assert_eq!(
        yaml_error(YAML_AUTHORED_RESPONSE_MARSHAL),
        BASELINE_OPAQUE_YAML_STEPS
    );
    assert_eq!(
        yaml_error(YAML_MIXED_POSITIONAL_MAPPING_ROUTES),
        BASELINE_YAML_MIXED_POSITIONAL
    );
    assert_eq!(
        yaml_error(YAML_CIRCUIT_BREAKER_FALLBACK_THEN_BAD_MAIN),
        BASELINE_OPAQUE_YAML_CB_FALLBACK
    );
    assert_eq!(yaml_error(YAML_SCALAR_STEP), BASELINE_OPAQUE_YAML_STEPS);

    // --- ELIGIBLE fixtures (Task 1.3 wired the YAML seams) ---
    assert_eq!(
        yaml_error(YAML_SCRIPT_UNKNOWN_LANG),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(
        yaml_error(YAML_SCRIPT_SCALAR_42),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_SCALAR_42}")
    );
    assert_eq!(
        yaml_error(YAML_SCRIPT_LIST),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_LIST}")
    );
    assert_eq!(
        yaml_error(YAML_THROTTLE_EMPTY),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_THROTTLE_EMPTY}")
    );
    assert_eq!(
        yaml_error(YAML_THROTTLE_WRONG_TYPE),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_THROTTLE_WRONG_TYPE}")
    );
    assert_eq!(
        yaml_error(YAML_SCRIPT_PLUS_VALID_SIBLING),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_UNKNOWN_LANG}")
    );

    // --- JSON fixtures (Task 1.4 wired the non-probe JSON seams) ---
    assert_eq!(
        json_error(JSON_SCRIPT_UNKNOWN_LANG),
        format!("{BASELINE_OPAQUE_JSON_UNKNOWN_LANG}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(
        json_error(JSON_SCRIPT_SCALAR_42),
        format!("{BASELINE_JSON_SCALAR_42}{SUFFIX_JSON_SCRIPT_SCALAR_42}")
    );
    assert_eq!(
        json_error(JSON_THROTTLE_EMPTY),
        format!("{BASELINE_JSON_THROTTLE_EMPTY}{SUFFIX_JSON_THROTTLE_EMPTY}")
    );
    assert_eq!(
        json_error(JSON_THROTTLE_WRONG_TYPE),
        format!("{BASELINE_JSON_THROTTLE_WRONG_TYPE}{SUFFIX_JSON_THROTTLE_WRONG_TYPE}")
    );
    assert_eq!(
        json_error(JSON_DUPLICATE_ROUTE_ID),
        BASELINE_JSON_DUPLICATE_FIELD
    );
    assert_eq!(
        json_error(JSON_MIXED_POSITIONAL_MAPPING_ROUTES),
        BASELINE_JSON_MIXED_POSITIONAL
    );

    // --- LOWERING fixture (unchanged) ---
    assert_eq!(
        yaml_error(YAML_SCRIPT_SOURCE_WITHOUT_LANGUAGE),
        BASELINE_YAML_LOWERING
    );

    // --- QUIET fixtures (today's public messages; quiet twins pinned
    //     in-crate in yaml.rs/json.rs) ---
    assert_eq!(BASELINE_QUIET_YAML_MESSAGE, BASELINE_OPAQUE_YAML_STEPS);
    assert_eq!(
        yaml_error(QUIET_YAML_DOC),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(
        json_error(QUIET_JSON_DOC),
        format!("{BASELINE_OPAQUE_JSON_UNKNOWN_LANG}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(
        BASELINE_QUIET_JSON_MESSAGE,
        "Route error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 80"
    );
}

#[test]
fn corpus_baselines_captured() {
    // Valid route accepted in both formats.
    assert!(parse_yaml(YAML_CORPUS_VALID).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_yaml_to_declarative(YAML_CORPUS_VALID).unwrap()
        ),
        BASELINE_YAML_VALID_AST
    );
    assert!(parse_json(JSON_CORPUS_VALID).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_json_to_declarative(JSON_CORPUS_VALID).unwrap()
        ),
        BASELINE_JSON_VALID_AST
    );

    // `script: {lang: rhai}` rejected in both formats.
    assert_eq!(
        yaml_error(YAML_SCRIPT_UNKNOWN_LANG),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(
        json_error(JSON_SCRIPT_UNKNOWN_LANG),
        format!("{BASELINE_OPAQUE_JSON_UNKNOWN_LANG}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}")
    );

    // Duplicate JSON key rejected.
    assert_eq!(
        json_error(JSON_DUPLICATE_ROUTE_ID),
        BASELINE_JSON_DUPLICATE_FIELD
    );

    // `script: 42` rejected in both formats.
    assert_eq!(
        yaml_error(YAML_SCRIPT_SCALAR_42),
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_SCALAR_42}")
    );
    assert_eq!(
        json_error(JSON_SCRIPT_SCALAR_42),
        format!("{BASELINE_JSON_SCALAR_42}{SUFFIX_JSON_SCRIPT_SCALAR_42}")
    );

    // Positional seq→struct step accepted in both formats.
    assert!(parse_yaml(YAML_CORPUS_POSITIONAL_STEPS).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_yaml_to_declarative(YAML_CORPUS_POSITIONAL_STEPS).unwrap()
        ),
        BASELINE_YAML_POSITIONAL_STEPS_AST
    );
    assert!(parse_json(JSON_CORPUS_POSITIONAL_STEPS).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_json_to_declarative(JSON_CORPUS_POSITIONAL_STEPS).unwrap()
        ),
        BASELINE_JSON_POSITIONAL_STEPS_AST
    );

    // LoopData untagged payloads + DelayBody shorthand accepted.
    assert!(parse_yaml(YAML_CORPUS_LOOP_3).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_yaml_to_declarative(YAML_CORPUS_LOOP_3).unwrap()
        ),
        BASELINE_YAML_LOOP_3_AST
    );
    assert!(parse_json(JSON_CORPUS_LOOP_3).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_json_to_declarative(JSON_CORPUS_LOOP_3).unwrap()
        ),
        BASELINE_JSON_LOOP_3_AST
    );
    assert!(parse_yaml(YAML_CORPUS_LOOP_COUNT_2).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_yaml_to_declarative(YAML_CORPUS_LOOP_COUNT_2).unwrap()
        ),
        BASELINE_YAML_LOOP_COUNT_2_AST
    );
    assert!(parse_json(JSON_CORPUS_LOOP_COUNT_2).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_json_to_declarative(JSON_CORPUS_LOOP_COUNT_2).unwrap()
        ),
        BASELINE_JSON_LOOP_COUNT_2_AST
    );
    assert!(parse_yaml(YAML_CORPUS_DELAY_3).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_yaml_to_declarative(YAML_CORPUS_DELAY_3).unwrap()
        ),
        BASELINE_YAML_DELAY_3_AST
    );
    assert!(parse_json(JSON_CORPUS_DELAY_3).is_ok());
    assert_eq!(
        format!(
            "{:?}",
            parse_json_to_declarative(JSON_CORPUS_DELAY_3).unwrap()
        ),
        BASELINE_JSON_DELAY_3_AST
    );
}

// ---------------------------------------------------------------------------
// Task 1.3 — YAML seam wiring (SourceAuthored / Substituted)
// ---------------------------------------------------------------------------

const ENV_KEY_SENTINEL: &str = "env_sentinel_key_42";
const ENV_STRING_SENTINEL: &str = "SENTINEL_VALUE_9";
const ENV_NUMERIC_SENTINEL: &str = "1234567890123456";

/// Malformed `script` step whose unknown field name is substituted from the
/// env lookup; the known `source` value carries string and numeric sentinels.
const YAML_ENV_KEY_UNKNOWN_FIELD: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          '${env:RC_DIAG_KEY}': rhai\n          source: \"SENTINEL_VALUE_9 1234567890123456\"\n";

const ENV_SUFFIX_NAME_FREE: &str = " — step key `script` rejected: unknown field";

fn env_key_lookup(name: &str) -> Option<String> {
    match name {
        "RC_DIAG_KEY" => Some(ENV_KEY_SENTINEL.to_string()),
        _ => None,
    }
}

fn assert_no_env_sentinels(text: &str, context: &str) {
    for sentinel in [
        ENV_KEY_SENTINEL,
        ENV_STRING_SENTINEL,
        ENV_NUMERIC_SENTINEL,
        "unknown field `",
    ] {
        assert!(
            !text.contains(sentinel),
            "{context}: sentinel/field name `{sentinel}` leaked: {text}"
        );
    }
}

struct ErrorFieldVisitor<'a>(&'a mut Option<String>);

impl tracing::field::Visit for ErrorFieldVisitor<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "error" {
            *self.0 = Some(format!("{value:?}"));
        }
    }
}

/// `tracing_subscriber` layer recording every ERROR event's `error` field
/// emitted under the installing thread's default subscriber. Mirrors the
/// in-crate capture layers (`discovery.rs` / `compile.rs`).
struct ErrorFieldCaptureLayer {
    fields: Arc<Mutex<Vec<String>>>,
}

impl<S> tracing_subscriber::Layer<S> for ErrorFieldCaptureLayer
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        if *event.metadata().level() != tracing::Level::ERROR {
            return;
        }
        let mut slot = None;
        event.record(&mut ErrorFieldVisitor(&mut slot));
        self.fields
            .lock()
            .expect("capture lock")
            .push(slot.unwrap_or_default());
    }
}

/// Run `body` under a thread-local subscriber capturing ERROR `error` fields
/// in order. Installs a bare global registry once (callsite-interest guard,
/// same rationale as `camel_dsl::test_support::ensure_global_tracing_default`).
fn capture_error_fields<T>(body: impl FnOnce() -> T) -> (T, Vec<String>) {
    use tracing_subscriber::prelude::*;
    static GLOBAL_INIT: std::sync::Once = std::sync::Once::new();
    GLOBAL_INIT.call_once(|| {
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    });
    let fields = Arc::new(Mutex::new(Vec::new()));
    let guard = tracing_subscriber::registry()
        .with(ErrorFieldCaptureLayer {
            fields: Arc::clone(&fields),
        })
        .set_default();
    let out = body();
    drop(guard);
    let captured = fields.lock().expect("capture lock").clone();
    (out, captured)
}

#[test]
fn yaml_source_authored_script_unknown_field_names_it() {
    let doc = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: rhai\n          source: \"1\"\n";
    let (result, logs) = capture_error_fields(|| parse_yaml(doc));
    let err = result
        .err()
        .expect("malformed script step must fail")
        .to_string();
    let expected = format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_UNKNOWN_LANG}");
    assert_eq!(err, expected);
    assert!(
        err.contains(&format!("at line 5 column 7{SUFFIX_SCRIPT_UNKNOWN_LANG}")),
        "suffix must land after the entire original error, got: {err}"
    );
    assert_eq!(
        logs,
        vec![format!(
            "YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep at line 5 column 7{SUFFIX_SCRIPT_UNKNOWN_LANG}"
        )],
        "the YAML error log field must carry the augmented text"
    );
}

#[test]
fn yaml_env_substituted_error_is_name_free() {
    let (result, logs) =
        capture_error_fields(|| parse_routes_with_env(YAML_ENV_KEY_UNKNOWN_FIELD, &env_key_lookup));
    let err = match result {
        Ok(_) => panic!("malformed env-substituted script step must fail"),
        Err(err) => err,
    };
    let message = match err {
        RoutesEnvError::Parse(CamelError::RouteError(message)) => message,
        other => panic!("expected RoutesEnvError::Parse(RouteError), got: {other:?}"),
    };
    assert_eq!(
        message.matches(ENV_SUFFIX_NAME_FREE).count(),
        1,
        "expected exactly one name-free suffix, got: {message}"
    );
    assert!(
        message.contains(
            "YAML DSL error: YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep"
        ),
        "expected the saved first-pass error composition, got: {message}"
    );
    assert_no_env_sentinels(&message, "saved first error");
    assert_eq!(
        logs.len(),
        1,
        "final-failure replay must log exactly one error event, got: {logs:?}"
    );
    assert!(
        logs[0].contains(ENV_SUFFIX_NAME_FREE),
        "the YAML log error field must carry the name-free suffix, got: {}",
        logs[0]
    );
    assert_no_env_sentinels(&logs[0], "YAML replay log");

    // The file-loader seam enters the same interpolated logging chain.
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("env-key.yaml");
    std::fs::write(&path, YAML_ENV_KEY_UNKNOWN_FIELD).expect("fixture write");
    let file_err = match load_from_file_with_env(&path, &env_key_lookup) {
        Ok(_) => panic!("malformed env-substituted script step must fail to load"),
        Err(err) => err.to_string(),
    };
    assert!(
        file_err.contains(ENV_SUFFIX_NAME_FREE),
        "load_from_file_with_env must carry the name-free suffix, got: {file_err}"
    );
    assert_no_env_sentinels(&file_err, "load_from_file_with_env error");
}

#[test]
fn yaml_discovery_replay_substituted() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("route-bad.yaml");
    std::fs::write(&path, YAML_ENV_KEY_UNKNOWN_FIELD).expect("fixture write");
    let pattern = path.to_string_lossy().to_string();
    let (result, logs) = capture_error_fields(|| {
        discover_routes_with_threshold_security_and_env(
            std::slice::from_ref(&pattern),
            DEFAULT_STREAM_CACHE_THRESHOLD,
            SecurityCompileContext::default(),
            &env_key_lookup,
        )
    });
    let err = match result {
        Ok(routes) => panic!(
            "malformed script step must fail discovery, got {} route(s)",
            routes.len()
        ),
        Err(err) => err,
    };
    let DiscoveryError::Yaml { error, .. } = &err else {
        panic!("expected DiscoveryError::Yaml, got: {err:?}");
    };
    assert_eq!(
        error.matches(ENV_SUFFIX_NAME_FREE).count(),
        1,
        "DiscoveryError::Yaml must carry exactly one name-free suffix, got: {error}"
    );
    assert!(
        error.contains(
            "YAML DSL error: YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep"
        ),
        "expected the replay error composition, got: {error}"
    );
    assert_no_env_sentinels(error, "DiscoveryError::Yaml");
    assert_eq!(
        logs.len(),
        1,
        "discovery final-failure replay logs exactly one error event, got: {logs:?}"
    );
    assert!(
        logs[0].contains(ENV_SUFFIX_NAME_FREE),
        "discovery replay log must carry the name-free suffix, got: {}",
        logs[0]
    );
    assert_no_env_sentinels(&logs[0], "discovery replay log");
}

#[test]
fn yaml_path_prefix_guard_and_bare_error_field() {
    // (a) The saved-first-error path (`parse_routes_with_env`): the
    //     parser-owned `routes[N].steps:` path prefix is recognized by the
    //     guard and receives the Substituted suffix (name-free).
    let saved = match parse_routes_with_env(YAML_SCRIPT_UNKNOWN_LANG, &|_| None) {
        Ok(_) => panic!("malformed script step must fail"),
        Err(err) => err,
    };
    let message = match saved {
        RoutesEnvError::Parse(CamelError::RouteError(message)) => message,
        other => panic!("expected RoutesEnvError::Parse(RouteError), got: {other:?}"),
    };
    assert!(
        message.contains(
            "YAML DSL error: YAML parse error: routes[0].steps: data did not match any variant of untagged enum RouteDslStep"
        ),
        "expected a path-prefixed composition, got: {message}"
    );
    assert!(
        message.ends_with(" — step key `script` rejected: unknown field"),
        "path-prefixed error must receive the Substituted suffix, got: {message}"
    );
    assert!(
        !message.contains("unknown field `"),
        "Substituted suffix must be name-free, got: {message}"
    );

    // (b) A non-parser-owned path carrying the SAME canonical sentence
    //     (`rest[...]`) must NOT be augmented; the returned error and the
    //     captured bare `error` log field stay byte-identical to today.
    let rest_doc = "rest:\n  - host: 127.0.0.1\n    port: 8080\n    path: /api\n    operations:\n      - method: GET\n        to: direct:out\n        steps:\n          - script:\n              lang: rhai\n";
    let (result, logs) = capture_error_fields(|| parse_yaml(rest_doc));
    let rest_err = result
        .err()
        .expect("malformed REST step must fail")
        .to_string();
    assert_eq!(
        rest_err,
        "Route error: YAML DSL error: YAML parse error: rest[0].operations[0].steps: data did not match any variant of untagged enum RouteDslStep at line 9 column 11"
    );
    assert_eq!(
        logs,
        vec![
            "rest[0].operations[0].steps: data did not match any variant of untagged enum RouteDslStep at line 9 column 11"
                .to_string()
        ],
        "non-guard error must keep today's bare `error` log field"
    );

    // (b2) The transacted pre-scan (Shape stage) also never matches the
    //      guard: returned error unchanged, no error event logged.
    let transacted_doc = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - transacted:\n          datasource: ds\n          nope: 1\n          steps: []\n";
    let (result, logs) = capture_error_fields(|| parse_yaml(transacted_doc));
    assert_eq!(
        result
            .err()
            .expect("unknown transacted key must fail")
            .to_string(),
        "Route error: YAML DSL error: transacted: unknown key(s) inside the block: nope (expected: datasource, steps)"
    );
    assert!(
        logs.is_empty(),
        "Shape-stage pre-scan failure logs nothing today, got: {logs:?}"
    );
}

// ---------------------------------------------------------------------------
// Task 1.4: JSON seam wiring (non-probe adapter)
// ---------------------------------------------------------------------------

/// JSON twin of the env-key-substituted unknown field: `${env:...}` in the
/// unknown KEY position resolves through the `:-default` form under a
/// defaults-only (`None`) lookup; a string and numeric sentinel ride the
/// known `source` value.
const JSON_ENV_KEY_UNKNOWN_FIELD: &str = r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":{"${env:RC_DIAG_KEY:-env_sentinel_key_42}":"rhai","source":"SENTINEL_VALUE_9 1234567890123456"}}]}]}"#;

fn no_env_lookup(_name: &str) -> Option<String> {
    None
}

fn json_materializer_error() -> String {
    let template = RouteTemplateSpec {
        id: "bad-json-template".into(),
        parameters: vec![TemplateParameterSpec {
            name: "SUFFIX".into(),
            default_value: None,
            description: None,
            parameter_type: TemplateParamType::String,
        }],
        routes: vec![serde_json::json!({
            "id": "r1-{{SUFFIX}}",
            "from": "direct:start",
            "steps": [{"script": {"lang": "rhai"}}]
        })],
    };
    let templated = TemplatedRouteSpec {
        route_template_ref: "bad-json-template".into(),
        route_id: None,
        parameters: [("SUFFIX".to_string(), "x".to_string())]
            .into_iter()
            .collect(),
    };
    match materialize_template(&template, &templated) {
        Ok((routes, _)) => panic!(
            "malformed materialized step must fail, got {} route(s)",
            routes.len()
        ),
        Err(err) => err.to_string(),
    }
}

#[test]
fn json_source_authored_script_unknown_field_names_it() {
    let doc = JSON_SCRIPT_UNKNOWN_LANG;
    let err = json_error(doc);
    let expected = format!("{BASELINE_OPAQUE_JSON_UNKNOWN_LANG}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}");
    assert_eq!(err, expected);
    assert_eq!(
        err.matches(SUFFIX_JSON_SCRIPT_UNKNOWN_LANG).count(),
        1,
        "expected exactly one suffix, got: {err}"
    );
    assert!(
        err.contains(&format!(
            "at line 1 column 80{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}"
        )),
        "suffix must land after the entire original error, got: {err}"
    );
}

#[test]
fn json_env_saved_first_error_augmented_substituted() {
    let result = parse_json_routes_with_env(JSON_ENV_KEY_UNKNOWN_FIELD, &no_env_lookup);
    let err = match result {
        Ok(routes) => panic!(
            "malformed env-substituted JSON script step must fail, got {} route(s)",
            routes.len()
        ),
        Err(err) => err,
    };
    let message = match err {
        RoutesEnvError::Parse(CamelError::RouteError(message)) => message,
        other => panic!("expected RoutesEnvError::Parse(RouteError), got: {other:?}"),
    };
    assert_eq!(
        message.matches(ENV_SUFFIX_NAME_FREE).count(),
        1,
        "expected exactly one name-free suffix, got: {message}"
    );
    assert!(
        message.contains(
            "JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep"
        ),
        "expected the saved first-pass error composition, got: {message}"
    );
    assert!(
        !message.contains("routes["),
        "Substituted suffix must be pathless, got: {message}"
    );
    assert_no_env_sentinels(&message, "JSON saved first error");
}

#[test]
fn json_materializer_substituted() {
    let err = json_materializer_error();
    assert_eq!(
        err.matches(ENV_SUFFIX_NAME_FREE).count(),
        1,
        "expected exactly one name-free suffix on the materialization error, got: {err}"
    );
    assert!(
        err.contains("JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep"),
        "expected the materialized parse error composition, got: {err}"
    );
    assert!(
        !err.contains("unknown field `"),
        "Substituted suffix must not name the field, got: {err}"
    );
}

#[test]
fn json_pre_scan_counterexample_byte_identical() {
    // The unknown transacted key LITERALLY spells the canonical untagged-step
    // sentence; the pre-scan echoes it verbatim (`unknown key(s) ...: <key>`).
    // The parser-owned-prefix guard must NOT fire on that composition.
    let doc = r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"transacted":{"datasource":"ds","data did not match any variant of untagged enum RouteDslStep":"x","steps":[]}}]}]}"#;
    let err = json_error(doc);
    assert_eq!(
        err,
        "Route error: JSON DSL error: transacted: unknown key(s) inside the block: data did not match any variant of untagged enum RouteDslStep (expected: datasource, steps)"
    );
    assert!(
        !err.contains(" — step key `"),
        "pre-scan output must stay byte-identical (no suffix), got: {err}"
    );
}

#[test]
fn json_discovery_saved_first_error_augmented() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("route-bad.json");
    std::fs::write(&path, JSON_ENV_KEY_UNKNOWN_FIELD).expect("fixture write");
    let pattern = path.to_string_lossy().to_string();
    let result = discover_routes_with_threshold_security_and_env(
        &[pattern],
        DEFAULT_STREAM_CACHE_THRESHOLD,
        SecurityCompileContext::default(),
        &no_env_lookup,
    );
    let err = match result {
        Ok(routes) => panic!(
            "malformed JSON script step must fail discovery, got {} route(s)",
            routes.len()
        ),
        Err(err) => err,
    };
    let DiscoveryError::Json { error, .. } = &err else {
        panic!("expected DiscoveryError::Json, got: {err:?}");
    };
    assert_eq!(
        error.matches(ENV_SUFFIX_NAME_FREE).count(),
        1,
        "DiscoveryError::Json must carry exactly one name-free suffix, got: {error}"
    );
    assert!(
        error.contains(
            "JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep"
        ),
        "expected the saved first-pass error composition, got: {error}"
    );
    assert!(
        !error.contains("routes["),
        "Substituted suffix must be pathless, got: {error}"
    );
    assert_no_env_sentinels(error, "DiscoveryError::Json");
}

// ---------------------------------------------------------------------------
// Task 1.5: Acceptance-invariant guardrails
// ---------------------------------------------------------------------------

/// The eleven `#[serde(untagged)]` enums in `route_ast.rs` and the exact
/// attribute block immediately above each declaration (comments stripped).
/// Any added/removed/changed derive or serde attribute breaks this snapshot.
const UNTAGGED_ENUM_ATTRIBUTE_SNAPSHOT: &[(&str, &[&str])] = &[
    (
        "RouteDslStep",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "DelayBody",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "LoopData",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "SetBodyData",
        &[
            r#"#[cfg_attr(feature = "schema", derive(ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[allow(clippy::large_enum_variant)]"#,
        ],
    ),
    (
        "LogBody",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
            r#"#[allow(clippy::large_enum_variant)]"#,
        ],
    ),
    (
        "LogMessageData",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
            r#"#[allow(clippy::large_enum_variant)]"#,
        ],
    ),
    (
        "SplitExpressionYaml",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "StreamCacheBody",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "SamplingBody",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "CacheBody",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
    (
        "EnrichBody",
        &[
            r#"#[cfg_attr(feature = "schema", derive(schemars::JsonSchema, ts_rs::TS))]"#,
            r#"#[derive(Deserialize, Debug, Clone)]"#,
            r#"#[serde(untagged)]"#,
            r#"#[cfg_attr(feature = "schema", schemars(untagged))]"#,
        ],
    ),
];

/// FNV-1a 64-bit checksum (stable, dependency-free).
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Extract the contiguous attribute lines immediately above `pub enum <name>`.
/// Doc/line comments interleaved inside that block are skipped; a blank line
/// or any non-attribute line ends the block.
fn enum_attribute_block(source: &str, enum_name: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let decl_prefix = format!("pub enum {enum_name} ");
    let decl_exact = format!("pub enum {enum_name} {{");
    let index = lines
        .iter()
        .position(|line| {
            let trimmed = line.trim();
            trimmed.starts_with(&decl_prefix) || trimmed == decl_exact
        })
        .unwrap_or_else(|| panic!("enum `{enum_name}` not found in route_ast.rs"));
    let mut attrs = Vec::new();
    let mut cursor = index;
    while cursor > 0 {
        cursor -= 1;
        let trimmed = lines[cursor].trim();
        if trimmed.starts_with("#[") {
            attrs.push(trimmed.to_string());
        } else if trimmed.starts_with("//") {
            continue;
        } else {
            break;
        }
    }
    attrs.reverse();
    attrs
}

/// Extract the `[workspace.dependencies]` section byte-exact, from its header
/// line through the newline before the next top-level `[section]` header.
fn workspace_dependencies_section(manifest: &str) -> &str {
    const HEADER: &str = "[workspace.dependencies]\n";
    let start = manifest
        .find(HEADER)
        .expect("workspace Cargo.toml must contain [workspace.dependencies]");
    let body_start = start + HEADER.len();
    let body = &manifest[body_start..];
    let body_end = body.find("\n[").map_or(body.len(), |i| i + 1);
    &manifest[start..body_start + body_end]
}

/// Pinned checksums: Task 1.5 capture; camel-dsl manifest refreshed for the rc-luew6 contract-test dev-dependencies.
const CAMEL_DSL_CARGO_TOML_FNV1A_64: u64 = 0xb276_48ba_8169_df54;
const CAMEL_DSL_CARGO_TOML_BYTES: usize = 2163;
const WORKSPACE_DEPS_SECTION_FNV1A_64: u64 = 0xcc3b_adde_98a2_9d5a;
const WORKSPACE_DEPS_SECTION_BYTES: usize = 15264;

#[test]
fn derives_untagged_surface_unchanged() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let route_ast = std::fs::read_to_string(manifest_dir.join("src/route_ast.rs"))
        .expect("read camel-dsl src/route_ast.rs");
    let untagged_attr_lines = route_ast
        .lines()
        .filter(|line| line.trim() == "#[serde(untagged)]")
        .count();
    assert_eq!(
        untagged_attr_lines,
        UNTAGGED_ENUM_ATTRIBUTE_SNAPSHOT.len(),
        "the untagged enum surface must stay exactly the eleven pinned enums"
    );
    for (enum_name, expected_attrs) in UNTAGGED_ENUM_ATTRIBUTE_SNAPSHOT {
        let actual = enum_attribute_block(&route_ast, enum_name);
        let expected: Vec<String> = expected_attrs.iter().map(|s| s.to_string()).collect();
        assert_eq!(
            actual, expected,
            "attribute block for untagged enum `{enum_name}` drifted"
        );
        assert!(
            actual.iter().any(|line| line == "#[serde(untagged)]"),
            "`{enum_name}` must stay #[serde(untagged)]"
        );
        assert!(
            actual
                .iter()
                .any(|line| line.contains("Deserialize") && line.starts_with("#[derive(")),
            "`{enum_name}` must keep its Deserialize derive"
        );
    }

    // Manifests are byte-identical to the pinned copies: no new dependencies.
    let dsl_manifest_bytes =
        std::fs::read(manifest_dir.join("Cargo.toml")).expect("read camel-dsl Cargo.toml");
    assert_eq!(
        dsl_manifest_bytes.len(),
        CAMEL_DSL_CARGO_TOML_BYTES,
        "crates/camel-dsl/Cargo.toml byte length changed"
    );
    assert_eq!(
        fnv1a_64(&dsl_manifest_bytes),
        CAMEL_DSL_CARGO_TOML_FNV1A_64,
        "crates/camel-dsl/Cargo.toml checksum changed (new dependency?)"
    );
    let dsl_manifest = String::from_utf8(dsl_manifest_bytes).expect("camel-dsl Cargo.toml UTF-8");
    assert!(
        !dsl_manifest.contains("augment"),
        "crates/camel-dsl/Cargo.toml must not gain an augment dependency"
    );

    let workspace_manifest_path = manifest_dir.join("../..").join("Cargo.toml");
    let workspace_manifest =
        std::fs::read_to_string(&workspace_manifest_path).expect("read workspace Cargo.toml");
    let deps_section = workspace_dependencies_section(&workspace_manifest);
    assert_eq!(
        deps_section.len(),
        WORKSPACE_DEPS_SECTION_BYTES,
        "workspace [workspace.dependencies] byte length changed"
    );
    assert_eq!(
        fnv1a_64(deps_section.as_bytes()),
        WORKSPACE_DEPS_SECTION_FNV1A_64,
        "workspace [workspace.dependencies] checksum changed (new dependency?)"
    );
    assert!(
        !deps_section.contains("augment"),
        "workspace [workspace.dependencies] must not gain an augment dependency"
    );
}

/// Step-level duplicate JSON key document (Task 1.5/tasks.md corpus row).
const JSON_DUPLICATE_STEP_TO: &str =
    r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"to":"direct:a","to":"direct:b"}]}]}"#;

#[derive(Clone, Copy)]
enum CorpusFormat {
    Yaml,
    Json,
}

struct CorpusCase {
    name: &'static str,
    format: CorpusFormat,
    doc: &'static str,
    expect_accept: bool,
    expected_ast: Option<&'static str>,
}

/// The pinned accept/reject corpus. `expected_ast` is the `Debug` snapshot of
/// `parse_*_to_declarative` for accepted rows (captured in Task 1.1).
const CORPUS_CASES: &[CorpusCase] = &[
    CorpusCase {
        name: "yaml_valid_route",
        format: CorpusFormat::Yaml,
        doc: YAML_CORPUS_VALID,
        expect_accept: true,
        expected_ast: Some(BASELINE_YAML_VALID_AST),
    },
    CorpusCase {
        name: "json_valid_route",
        format: CorpusFormat::Json,
        doc: JSON_CORPUS_VALID,
        expect_accept: true,
        expected_ast: Some(BASELINE_JSON_VALID_AST),
    },
    CorpusCase {
        name: "yaml_script_unknown_lang",
        format: CorpusFormat::Yaml,
        doc: YAML_SCRIPT_UNKNOWN_LANG,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "json_script_unknown_lang",
        format: CorpusFormat::Json,
        doc: JSON_SCRIPT_UNKNOWN_LANG,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "yaml_script_scalar_42",
        format: CorpusFormat::Yaml,
        doc: YAML_SCRIPT_SCALAR_42,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "json_script_scalar_42",
        format: CorpusFormat::Json,
        doc: JSON_SCRIPT_SCALAR_42,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "json_duplicate_route_id",
        format: CorpusFormat::Json,
        doc: JSON_DUPLICATE_ROUTE_ID,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "json_duplicate_step_key",
        format: CorpusFormat::Json,
        doc: JSON_DUPLICATE_STEP_TO,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "yaml_positional_steps",
        format: CorpusFormat::Yaml,
        doc: YAML_CORPUS_POSITIONAL_STEPS,
        expect_accept: true,
        expected_ast: Some(BASELINE_YAML_POSITIONAL_STEPS_AST),
    },
    CorpusCase {
        name: "json_positional_steps",
        format: CorpusFormat::Json,
        doc: JSON_CORPUS_POSITIONAL_STEPS,
        expect_accept: true,
        expected_ast: Some(BASELINE_JSON_POSITIONAL_STEPS_AST),
    },
    CorpusCase {
        name: "yaml_loop_3",
        format: CorpusFormat::Yaml,
        doc: YAML_CORPUS_LOOP_3,
        expect_accept: true,
        expected_ast: Some(BASELINE_YAML_LOOP_3_AST),
    },
    CorpusCase {
        name: "json_loop_3",
        format: CorpusFormat::Json,
        doc: JSON_CORPUS_LOOP_3,
        expect_accept: true,
        expected_ast: Some(BASELINE_JSON_LOOP_3_AST),
    },
    CorpusCase {
        name: "yaml_loop_count_2",
        format: CorpusFormat::Yaml,
        doc: YAML_CORPUS_LOOP_COUNT_2,
        expect_accept: true,
        expected_ast: Some(BASELINE_YAML_LOOP_COUNT_2_AST),
    },
    CorpusCase {
        name: "json_loop_count_2",
        format: CorpusFormat::Json,
        doc: JSON_CORPUS_LOOP_COUNT_2,
        expect_accept: true,
        expected_ast: Some(BASELINE_JSON_LOOP_COUNT_2_AST),
    },
    CorpusCase {
        name: "yaml_delay_3",
        format: CorpusFormat::Yaml,
        doc: YAML_CORPUS_DELAY_3,
        expect_accept: true,
        expected_ast: Some(BASELINE_YAML_DELAY_3_AST),
    },
    CorpusCase {
        name: "json_delay_3",
        format: CorpusFormat::Json,
        doc: JSON_CORPUS_DELAY_3,
        expect_accept: true,
        expected_ast: Some(BASELINE_JSON_DELAY_3_AST),
    },
    // Quiet-twin fixtures: the crate-private quiet surfaces are pinned by the
    // in-crate `step_diagnostics_quiet_tests` modules (run under `--lib`); the
    // public parse must reject the same documents.
    CorpusCase {
        name: "quiet_yaml_twin",
        format: CorpusFormat::Yaml,
        doc: QUIET_YAML_DOC,
        expect_accept: false,
        expected_ast: None,
    },
    CorpusCase {
        name: "quiet_json_twin",
        format: CorpusFormat::Json,
        doc: QUIET_JSON_DOC,
        expect_accept: false,
        expected_ast: None,
    },
];

#[test]
fn corpus_accept_reject_set_identical() {
    for case in CORPUS_CASES {
        let parsed_ok = match case.format {
            CorpusFormat::Yaml => parse_yaml(case.doc).is_ok(),
            CorpusFormat::Json => parse_json(case.doc).is_ok(),
        };
        assert_eq!(
            parsed_ok, case.expect_accept,
            "{}: accept/reject verdict drifted from the pinned corpus",
            case.name
        );

        let declarative_ok = match case.format {
            CorpusFormat::Yaml => parse_yaml_to_declarative(case.doc).is_ok(),
            CorpusFormat::Json => parse_json_to_declarative(case.doc).is_ok(),
        };
        assert_eq!(
            declarative_ok, case.expect_accept,
            "{}: declarative parse accept/reject verdict drifted",
            case.name
        );

        if case.expect_accept {
            let ast = match case.format {
                CorpusFormat::Yaml => format!(
                    "{:?}",
                    parse_yaml_to_declarative(case.doc)
                        .unwrap_or_else(|e| panic!("{}: expected accept, got: {e}", case.name))
                ),
                CorpusFormat::Json => format!(
                    "{:?}",
                    parse_json_to_declarative(case.doc)
                        .unwrap_or_else(|e| panic!("{}: expected accept, got: {e}", case.name))
                ),
            };
            let expected_ast = case
                .expected_ast
                .unwrap_or_else(|| panic!("{}: missing AST snapshot", case.name));
            assert_eq!(
                ast, expected_ast,
                "{}: accepted AST snapshot drifted",
                case.name
            );
        } else {
            let err = match case.format {
                CorpusFormat::Yaml => parse_yaml(case.doc)
                    .err()
                    .unwrap_or_else(|| panic!("{}: expected reject, got Ok", case.name))
                    .to_string(),
                CorpusFormat::Json => parse_json(case.doc)
                    .err()
                    .unwrap_or_else(|| panic!("{}: expected reject, got Ok", case.name))
                    .to_string(),
            };
            assert!(
                !err.is_empty(),
                "{}: rejection must carry an error message",
                case.name
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Task 1.6 — Provenance sentinel tests (single-failure fixtures)
// ---------------------------------------------------------------------------

const PROVENANCE_STR_SENTINEL: &str = "sentinel-str-776";
const PROVENANCE_NUMERIC_SENTINEL: &str = "4111111111111111";
const PROVENANCE_KEY_SENTINEL: &str = "sentinel-key-776";

/// Name-free suffix for an unknown-field cause (`Substituted` provenance).
const PROVENANCE_SUFFIX_UNKNOWN_FIELD: &str = ENV_SUFFIX_NAME_FREE;
/// Name-free suffix for a YAML `throttle.max_requests` type mismatch.
const PROVENANCE_SUFFIX_THROTTLE_INVALID_TYPE: &str =
    " — step key `throttle` rejected: invalid type: string, expected integer";
/// Name-free suffix for a JSON `throttle.max_requests` type mismatch.
const PROVENANCE_SUFFIX_JSON_THROTTLE_INVALID_TYPE: &str =
    " — step key `throttle` rejected: invalid type: string";

/// String sentinel as the unknown-field VALUE under `script` (one bad step).
const YAML_SENTINEL_STR_VALUE: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          lang: \"sentinel-str-776\"\n";
/// Quoted numeric sentinel under the known field `throttle.max_requests` (one
/// bad step; a bare number would be a valid `usize`).
const YAML_SENTINEL_NUMERIC_VALUE: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - throttle:\n          max_requests: \"4111111111111111\"\n          period_secs: 1\n";
/// Env-substituted KEY sentinel as the unknown field name under `script` (one
/// bad step; the `:-fallback` supplies the sentinel value).
const YAML_SENTINEL_ENV_KEY: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - script:\n          '${env:PROVENANCE_KEY:-sentinel-key-776}': 1\n";

fn assert_no_provenance_sentinels(text: &str, context: &str) {
    for sentinel in [
        PROVENANCE_STR_SENTINEL,
        PROVENANCE_NUMERIC_SENTINEL,
        PROVENANCE_KEY_SENTINEL,
    ] {
        assert!(
            !text.contains(sentinel),
            "{context}: sentinel `{sentinel}` leaked: {text}"
        );
    }
    assert!(
        !text.contains("unknown field `"),
        "{context}: Substituted suffix must be name-free: {text}"
    );
}

#[test]
fn env_sentinel_absent_from_returned_error_and_log() {
    let cases = [
        (
            YAML_SENTINEL_STR_VALUE,
            PROVENANCE_SUFFIX_UNKNOWN_FIELD,
            "string sentinel value",
        ),
        (
            YAML_SENTINEL_NUMERIC_VALUE,
            PROVENANCE_SUFFIX_THROTTLE_INVALID_TYPE,
            "quoted numeric sentinel value",
        ),
        (
            YAML_SENTINEL_ENV_KEY,
            PROVENANCE_SUFFIX_UNKNOWN_FIELD,
            "substituted key sentinel",
        ),
    ];
    for (doc, suffix, label) in cases {
        let (result, logs) = capture_error_fields(|| parse_routes_with_env(doc, &no_env_lookup));
        let message = match result {
            Ok(routes) => panic!(
                "{label}: malformed env-substituted step must fail, got {} route(s)",
                routes.len()
            ),
            Err(RoutesEnvError::Parse(CamelError::RouteError(message))) => message,
            Err(other) => {
                panic!("{label}: expected RoutesEnvError::Parse(RouteError), got: {other:?}")
            }
        };
        assert_eq!(
            message.matches(suffix).count(),
            1,
            "{label}: expected exactly one name-free suffix, got: {message}"
        );
        assert_no_provenance_sentinels(&message, label);
        assert_eq!(
            logs.len(),
            1,
            "{label}: final-failure replay must log exactly one error event, got: {logs:?}"
        );
        assert!(
            logs[0].contains(suffix),
            "{label}: YAML log `error` field must carry the name-free suffix, got: {}",
            logs[0]
        );
        assert_no_provenance_sentinels(&logs[0], &format!("{label} YAML replay log"));
    }
}

#[test]
fn discovery_sentinel_absent() {
    let cases = [
        (
            YAML_SENTINEL_STR_VALUE,
            PROVENANCE_SUFFIX_UNKNOWN_FIELD,
            "string sentinel value",
        ),
        (
            YAML_SENTINEL_NUMERIC_VALUE,
            PROVENANCE_SUFFIX_THROTTLE_INVALID_TYPE,
            "quoted numeric sentinel value",
        ),
        (
            YAML_SENTINEL_ENV_KEY,
            PROVENANCE_SUFFIX_UNKNOWN_FIELD,
            "substituted key sentinel",
        ),
    ];
    for (doc, suffix, label) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("route-bad.yaml");
        std::fs::write(&path, doc).expect("fixture write");
        let pattern = path.to_string_lossy().to_string();
        let (result, logs) = capture_error_fields(|| {
            discover_routes_with_threshold_security_and_env(
                std::slice::from_ref(&pattern),
                DEFAULT_STREAM_CACHE_THRESHOLD,
                SecurityCompileContext::default(),
                &no_env_lookup,
            )
        });
        let err = match result {
            Ok(routes) => panic!(
                "{label}: malformed discovery step must fail, got {} route(s)",
                routes.len()
            ),
            Err(err) => err,
        };
        let DiscoveryError::Yaml { error, .. } = &err else {
            panic!("{label}: expected DiscoveryError::Yaml, got: {err:?}");
        };
        assert_eq!(
            error.matches(suffix).count(),
            1,
            "{label}: expected exactly one name-free suffix in DiscoveryError::Yaml, got: {error}"
        );
        assert_no_provenance_sentinels(error, label);
        assert_eq!(
            logs.len(),
            1,
            "{label}: discovery final-failure replay must log exactly one error event, got: {logs:?}"
        );
        assert!(
            logs[0].contains(suffix),
            "{label}: discovery replay log must carry the name-free suffix, got: {}",
            logs[0]
        );
        assert_no_provenance_sentinels(&logs[0], &format!("{label} discovery replay log"));
    }
}

#[test]
fn discovery_json_sentinel_absent() {
    let doc = r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":{"lang":"sentinel-str-776"}}]}]}"#;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("route-bad.json");
    std::fs::write(&path, doc).expect("fixture write");
    let pattern = path.to_string_lossy().to_string();
    let (result, logs) = capture_error_fields(|| {
        discover_routes_with_threshold_security_and_env(
            std::slice::from_ref(&pattern),
            DEFAULT_STREAM_CACHE_THRESHOLD,
            SecurityCompileContext::default(),
            &no_env_lookup,
        )
    });
    let err = match result {
        Ok(routes) => panic!(
            "malformed JSON discovery step must fail, got {} route(s)",
            routes.len()
        ),
        Err(err) => err,
    };
    let DiscoveryError::Json { error, .. } = &err else {
        panic!("expected DiscoveryError::Json, got: {err:?}");
    };
    assert_eq!(
        error.matches(PROVENANCE_SUFFIX_UNKNOWN_FIELD).count(),
        1,
        "DiscoveryError::Json must carry exactly one name-free suffix, got: {error}"
    );
    assert_no_provenance_sentinels(error, "DiscoveryError::Json");
    for log in &logs {
        assert_no_provenance_sentinels(log, "JSON discovery log");
    }
}

fn materialize_sentinel_template(route_body: serde_json::Value) -> (String, Vec<String>) {
    let template = RouteTemplateSpec {
        id: "sentinel-template".into(),
        parameters: vec![],
        routes: vec![route_body],
    };
    let templated = TemplatedRouteSpec {
        route_template_ref: "sentinel-template".into(),
        route_id: None,
        parameters: Default::default(),
    };
    let (result, logs) = capture_error_fields(|| materialize_template(&template, &templated));
    let err = match result {
        Ok((routes, _)) => panic!(
            "malformed template must fail, materialized {} route(s)",
            routes.len()
        ),
        Err(err) => err.to_string(),
    };
    (err, logs)
}

#[test]
fn template_materializer_sentinel_absent() {
    let cases = [
        (
            serde_json::json!({
                "id": "r1",
                "from": "direct:start",
                "steps": [{"script": {"lang": PROVENANCE_STR_SENTINEL}}]
            }),
            PROVENANCE_SUFFIX_UNKNOWN_FIELD,
            "string sentinel value",
        ),
        (
            serde_json::json!({
                "id": "r1",
                "from": "direct:start",
                "steps": [{"throttle": {
                    "max_requests": PROVENANCE_NUMERIC_SENTINEL,
                    "period_secs": 1
                }}]
            }),
            PROVENANCE_SUFFIX_JSON_THROTTLE_INVALID_TYPE,
            "quoted numeric sentinel value",
        ),
        (
            serde_json::json!({
                "id": "r1",
                "from": "direct:start",
                "steps": [{"script": {PROVENANCE_KEY_SENTINEL: "rhai"}}]
            }),
            PROVENANCE_SUFFIX_UNKNOWN_FIELD,
            "already-substituted key sentinel",
        ),
    ];
    for (body, suffix, label) in cases {
        let (err, logs) = materialize_sentinel_template(body);
        assert_eq!(
            err.matches(suffix).count(),
            1,
            "{label}: expected exactly one name-free suffix, got: {err}"
        );
        assert_no_provenance_sentinels(&err, label);
        // The materializer chain may emit no log events; an empty capture
        // satisfies sentinel absence.
        for log in &logs {
            assert_no_provenance_sentinels(log, &format!("{label} materializer log"));
        }
    }
}

#[test]
fn source_authored_direct_parse_may_name_field() {
    let (result, logs) = capture_error_fields(|| parse_yaml(YAML_SCRIPT_UNKNOWN_LANG));
    let err = result
        .err()
        .expect("malformed script step must fail")
        .to_string();
    assert!(
        err.ends_with(SUFFIX_SCRIPT_UNKNOWN_LANG),
        "SourceAuthored suffix must name the field, got: {err}"
    );
    assert!(
        err.contains("`lang`"),
        "SourceAuthored suffix must contain `lang`, got: {err}"
    );
    assert_eq!(
        logs.len(),
        1,
        "direct parse failure must log exactly one error event, got: {logs:?}"
    );
    assert!(
        logs[0].contains("`lang`"),
        "direct parse error log must name the field, got: {}",
        logs[0]
    );
}

// ---------------------------------------------------------------------------
// Task 1.7 — Behavior matrix tests (Q2 matrix, per-class exact assertions)
// ---------------------------------------------------------------------------

/// Name-free substituted suffixes (no field name, no path) for the matrix
/// categories whose SourceAuthored suffix carries a field name.
const NAME_FREE_SUFFIX_SCRIPT_UNKNOWN_FIELD: &str = ENV_SUFFIX_NAME_FREE;
const NAME_FREE_SUFFIX_THROTTLE_MISSING_FIELD: &str =
    " — step key `throttle` rejected: missing field";
const NAME_FREE_SUFFIX_FILTER_UNKNOWN_FIELD: &str = " — step key `filter` rejected: unknown field";

/// JSON twin of the Task 1.1 YAML lossy duplicate-key baseline: duplicate
/// `to` key inside a step collapses to the opaque untagged-step message.
const BASELINE_JSON_DUPLICATE_STEP_TO: &str = "Route error: JSON DSL error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 87";

/// The transacted pre-scan echoes unknown keys verbatim; a key spelling the
/// canonical sentence must not open the augmentation path.
const YAML_PRE_SCAN_ECHO_ADVERSARIAL: &str = "routes:\n  - id: r1\n    from: direct:start\n    steps:\n      - transacted:\n          datasource: ds\n          \"data did not match any variant of untagged enum RouteDslStep\": 1\n          steps: []\n";
const BASELINE_YAML_PRE_SCAN_ECHO: &str = "Route error: YAML DSL error: transacted: unknown key(s) inside the block: data did not match any variant of untagged enum RouteDslStep (expected: datasource, steps)";

#[derive(Clone, Copy)]
enum MatrixFormat {
    Yaml,
    Json,
}

fn matrix_direct_error(format: MatrixFormat, doc: &str) -> String {
    match format {
        MatrixFormat::Yaml => yaml_error(doc),
        MatrixFormat::Json => json_error(doc),
    }
}

/// The saved first error at the env entry point (`parse_routes_with_env` /
/// `parse_json_routes_with_env`) is the inner `Route error:` message
/// (without the outer `Route error: ` display wrapper).
fn matrix_env_error_message(format: MatrixFormat, doc: &str) -> String {
    let result = match format {
        MatrixFormat::Yaml => parse_routes_with_env(doc, &no_env_lookup),
        MatrixFormat::Json => parse_json_routes_with_env(doc, &no_env_lookup),
    };
    match result {
        Ok(routes) => panic!("expected env parse error, got {} route(s)", routes.len()),
        Err(RoutesEnvError::Parse(CamelError::RouteError(message))) => message,
        Err(other) => panic!("expected RoutesEnvError::Parse(RouteError), got: {other:?}"),
    }
}

/// Discovery final-failure surface: `DiscoveryError::{Yaml,Json}` `error`
/// field (which is the full `Route error: ...` display string).
fn matrix_discovery_error_field(format: MatrixFormat, doc: &str) -> String {
    let dir = tempfile::tempdir().expect("tempdir");
    let (file_name, is_yaml) = match format {
        MatrixFormat::Yaml => ("matrix-route.yaml", true),
        MatrixFormat::Json => ("matrix-route.json", false),
    };
    let path = dir.path().join(file_name);
    std::fs::write(&path, doc).expect("fixture write");
    let pattern = path.to_string_lossy().to_string();
    let result = discover_routes_with_threshold_security_and_env(
        &[pattern],
        DEFAULT_STREAM_CACHE_THRESHOLD,
        SecurityCompileContext::default(),
        &no_env_lookup,
    );
    match result {
        Ok(routes) => panic!("expected discovery failure, got {} route(s)", routes.len()),
        Err(DiscoveryError::Yaml { error, .. }) if is_yaml => error,
        Err(DiscoveryError::Json { error, .. }) if !is_yaml => error,
        Err(other) => panic!("expected matching discovery error variant, got: {other:?}"),
    }
}

fn matrix_inner_message(full_baseline: &str) -> &str {
    full_baseline
        .strip_prefix("Route error: ")
        .expect("baseline carries the `Route error: ` prefix")
}

fn assert_substituted_suffix_shape(suffix: &str, context: &str) {
    for forbidden in [
        "unknown field `",
        "missing field `",
        "duplicate field `",
        "routes[",
        ".steps",
        "steps[",
    ] {
        assert!(
            !suffix.contains(forbidden),
            "{context}: Substituted suffix must be name-free and pathless (found `{forbidden}`): {suffix}"
        );
    }
}

// --- ELIGIBLE cases ---------------------------------------------------------

struct EligibleCase {
    name: &'static str,
    format: MatrixFormat,
    doc: &'static str,
    baseline: &'static str,
    authored_suffix: &'static str,
    substituted_suffix: &'static str,
}

const ELIGIBLE_CASES: &[EligibleCase] = &[
    EligibleCase {
        name: "yaml_script_unknown_lang",
        format: MatrixFormat::Yaml,
        doc: YAML_SCRIPT_UNKNOWN_LANG,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_SCRIPT_UNKNOWN_LANG,
        substituted_suffix: NAME_FREE_SUFFIX_SCRIPT_UNKNOWN_FIELD,
    },
    EligibleCase {
        name: "yaml_script_scalar_42",
        format: MatrixFormat::Yaml,
        doc: YAML_SCRIPT_SCALAR_42,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_SCRIPT_SCALAR_42,
        substituted_suffix: SUFFIX_SCRIPT_SCALAR_42,
    },
    EligibleCase {
        name: "yaml_script_list",
        format: MatrixFormat::Yaml,
        doc: YAML_SCRIPT_LIST,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_SCRIPT_LIST,
        substituted_suffix: SUFFIX_SCRIPT_LIST,
    },
    EligibleCase {
        name: "yaml_throttle_missing_max_requests",
        format: MatrixFormat::Yaml,
        doc: YAML_THROTTLE_EMPTY,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_THROTTLE_EMPTY,
        substituted_suffix: NAME_FREE_SUFFIX_THROTTLE_MISSING_FIELD,
    },
    EligibleCase {
        name: "yaml_throttle_max_requests_wrong_type",
        format: MatrixFormat::Yaml,
        doc: YAML_THROTTLE_WRONG_TYPE,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_THROTTLE_WRONG_TYPE,
        substituted_suffix: SUFFIX_THROTTLE_WRONG_TYPE,
    },
    EligibleCase {
        name: "yaml_script_with_valid_sibling",
        format: MatrixFormat::Yaml,
        doc: YAML_SCRIPT_PLUS_VALID_SIBLING,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_SCRIPT_UNKNOWN_LANG,
        substituted_suffix: NAME_FREE_SUFFIX_SCRIPT_UNKNOWN_FIELD,
    },
    EligibleCase {
        name: "yaml_filter_control_without_steps",
        format: MatrixFormat::Yaml,
        doc: YAML_FILTER_CONTROL_NO_STEPS,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        authored_suffix: SUFFIX_FILTER_CONTROL,
        substituted_suffix: NAME_FREE_SUFFIX_FILTER_UNKNOWN_FIELD,
    },
    EligibleCase {
        name: "json_script_unknown_lang",
        format: MatrixFormat::Json,
        doc: JSON_SCRIPT_UNKNOWN_LANG,
        baseline: BASELINE_OPAQUE_JSON_UNKNOWN_LANG,
        authored_suffix: SUFFIX_JSON_SCRIPT_UNKNOWN_LANG,
        substituted_suffix: NAME_FREE_SUFFIX_SCRIPT_UNKNOWN_FIELD,
    },
    EligibleCase {
        name: "json_script_scalar_42",
        format: MatrixFormat::Json,
        doc: JSON_SCRIPT_SCALAR_42,
        baseline: BASELINE_JSON_SCALAR_42,
        authored_suffix: SUFFIX_JSON_SCRIPT_SCALAR_42,
        substituted_suffix: SUFFIX_JSON_SCRIPT_SCALAR_42,
    },
    EligibleCase {
        name: "json_throttle_missing_max_requests",
        format: MatrixFormat::Json,
        doc: JSON_THROTTLE_EMPTY,
        baseline: BASELINE_JSON_THROTTLE_EMPTY,
        authored_suffix: SUFFIX_JSON_THROTTLE_EMPTY,
        substituted_suffix: NAME_FREE_SUFFIX_THROTTLE_MISSING_FIELD,
    },
    EligibleCase {
        name: "json_throttle_max_requests_wrong_type",
        format: MatrixFormat::Json,
        doc: JSON_THROTTLE_WRONG_TYPE,
        baseline: BASELINE_JSON_THROTTLE_WRONG_TYPE,
        authored_suffix: SUFFIX_JSON_THROTTLE_WRONG_TYPE,
        substituted_suffix: SUFFIX_JSON_THROTTLE_WRONG_TYPE,
    },
];

#[test]
fn matrix_eligible_cases_carry_exact_suffixes() {
    for case in ELIGIBLE_CASES {
        // Direct parse surface — SourceAuthored: canonical prefix + exactly
        // one field-naming suffix after the ENTIRE original error.
        let direct = matrix_direct_error(case.format, case.doc);
        let expected_direct = format!("{}{}", case.baseline, case.authored_suffix);
        assert_eq!(
            direct, expected_direct,
            "{}: direct parse surface must equal baseline + one authored suffix",
            case.name
        );
        assert!(
            direct.starts_with(case.baseline),
            "{}: suffix must land after the ENTIRE original error, got: {direct}",
            case.name
        );
        assert!(
            direct.contains("data did not match any variant of untagged enum RouteDslStep"),
            "{}: canonical prefix must be preserved, got: {direct}",
            case.name
        );
        assert_eq!(
            direct.matches(case.authored_suffix).count(),
            1,
            "{}: direct parse must carry exactly one authored suffix, got: {direct}",
            case.name
        );
        assert_eq!(
            direct.matches(" — step key `").count(),
            1,
            "{}: direct parse must carry exactly one suffix marker, got: {direct}",
            case.name
        );

        // Env entry surface — Substituted: name-free, pathless suffix after
        // the entire original (inner `Route error:` message).
        let env_message = matrix_env_error_message(case.format, case.doc);
        let expected_env = format!(
            "{}{}",
            matrix_inner_message(case.baseline),
            case.substituted_suffix
        );
        assert_eq!(
            env_message, expected_env,
            "{}: env entry surface must equal baseline + one name-free suffix",
            case.name
        );
        assert!(
            env_message.starts_with(matrix_inner_message(case.baseline)),
            "{}: env suffix must land after the ENTIRE original error, got: {env_message}",
            case.name
        );
        assert_eq!(
            env_message.matches(case.substituted_suffix).count(),
            1,
            "{}: env entry must carry exactly one substituted suffix, got: {env_message}",
            case.name
        );
        assert_eq!(
            env_message.matches(" — step key `").count(),
            1,
            "{}: env entry must carry exactly one suffix marker, got: {env_message}",
            case.name
        );
        assert_substituted_suffix_shape(case.substituted_suffix, case.name);

        // Discovery final-failure surface — Substituted: full display string
        // baseline + the same name-free suffix.
        let discovery_error = matrix_discovery_error_field(case.format, case.doc);
        let expected_discovery = format!("{}{}", case.baseline, case.substituted_suffix);
        assert_eq!(
            discovery_error, expected_discovery,
            "{}: discovery surface must equal baseline + one name-free suffix",
            case.name
        );
        assert_eq!(
            discovery_error.matches(case.substituted_suffix).count(),
            1,
            "{}: discovery must carry exactly one substituted suffix, got: {discovery_error}",
            case.name
        );
        assert_eq!(
            discovery_error.matches(" — step key `").count(),
            1,
            "{}: discovery must carry exactly one suffix marker, got: {discovery_error}",
            case.name
        );
    }
}

// --- BLOCKED cases ----------------------------------------------------------

struct BlockedCase {
    name: &'static str,
    format: MatrixFormat,
    doc: &'static str,
    baseline: &'static str,
    /// Location renumbering caused by the env/discovery parse-tree
    /// round-trip (the message is otherwise identical and unsuffixed).
    interpolation_location_shift: Option<(&'static str, &'static str)>,
    /// Explanation when env/discovery surfaces are not applicable because
    /// interpolation parses a different (reserialized) document.
    skipped_substituted_surfaces: Option<&'static str>,
}

const BLOCKED_CASES: &[BlockedCase] = &[
    BlockedCase {
        name: "yaml_nested_loop_bad_script",
        format: MatrixFormat::Yaml,
        doc: YAML_NESTED_LOOP_BAD_SCRIPT,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_filter_candidate_with_steps",
        format: MatrixFormat::Yaml,
        doc: YAML_FILTER_CANDIDATE_WITH_STEPS,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_sequential_not_bool_second_route",
        format: MatrixFormat::Yaml,
        doc: YAML_SEQUENTIAL_NOT_BOOL_SECOND_ROUTE,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_duplicate_key_then_bad_script",
        format: MatrixFormat::Yaml,
        doc: YAML_DUPLICATE_KEY_THEN_BAD_SCRIPT,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        // The env/discovery YAML arm interpolates by parse-tree walk and
        // re-serializes the document, which drops the duplicate key before
        // parsing: the lossy raw input exists only at the direct parse
        // surface (parse_yaml / parse_yaml_to_declarative).
        skipped_substituted_surfaces: Some(
            "env/discovery tree-walk interpolation drops the duplicate key before parsing",
        ),
    },
    BlockedCase {
        name: "yaml_unknown_step_key",
        format: MatrixFormat::Yaml,
        doc: YAML_UNKNOWN_STEP_KEY,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_authored_response_marshal",
        format: MatrixFormat::Yaml,
        doc: YAML_AUTHORED_RESPONSE_MARSHAL,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_scalar_step",
        format: MatrixFormat::Yaml,
        doc: YAML_SCALAR_STEP,
        baseline: BASELINE_OPAQUE_YAML_STEPS,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_mixed_positional_mapping_routes",
        format: MatrixFormat::Yaml,
        doc: YAML_MIXED_POSITIONAL_MAPPING_ROUTES,
        baseline: BASELINE_YAML_MIXED_POSITIONAL,
        interpolation_location_shift: Some(("at line 2 column 5", "at line 3 column 5")),
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "yaml_circuit_breaker_fallback_then_bad_main",
        format: MatrixFormat::Yaml,
        doc: YAML_CIRCUIT_BREAKER_FALLBACK_THEN_BAD_MAIN,
        baseline: BASELINE_OPAQUE_YAML_CB_FALLBACK,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "json_mixed_positional_mapping_routes",
        format: MatrixFormat::Json,
        doc: JSON_MIXED_POSITIONAL_MAPPING_ROUTES,
        baseline: BASELINE_JSON_MIXED_POSITIONAL,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "json_duplicate_route_id",
        format: MatrixFormat::Json,
        doc: JSON_DUPLICATE_ROUTE_ID,
        baseline: BASELINE_JSON_DUPLICATE_FIELD,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
    BlockedCase {
        name: "json_duplicate_step_key",
        format: MatrixFormat::Json,
        doc: JSON_DUPLICATE_STEP_TO,
        baseline: BASELINE_JSON_DUPLICATE_STEP_TO,
        interpolation_location_shift: None,
        skipped_substituted_surfaces: None,
    },
];

#[test]
fn matrix_blocked_cases_byte_identical_original() {
    for case in BLOCKED_CASES {
        let direct = matrix_direct_error(case.format, case.doc);
        assert_eq!(
            direct, case.baseline,
            "{}: blocked case must be byte-identical to the Task 1.1 baseline",
            case.name
        );
        assert!(
            !direct.contains(" — step key `"),
            "{}: blocked case must carry no suffix, got: {direct}",
            case.name
        );

        if case.skipped_substituted_surfaces.is_some() {
            continue;
        }

        let transformed_baseline = match case.interpolation_location_shift {
            Some((from, to)) => case.baseline.replacen(from, to, 1),
            None => case.baseline.to_string(),
        };

        let env_message = matrix_env_error_message(case.format, case.doc);
        assert_eq!(
            env_message,
            matrix_inner_message(&transformed_baseline),
            "{}: env entry surface must carry the unsuffixed original error",
            case.name
        );
        assert!(
            !env_message.contains(" — step key `"),
            "{}: env entry blocked case must carry no suffix, got: {env_message}",
            case.name
        );

        let discovery_error = matrix_discovery_error_field(case.format, case.doc);
        assert_eq!(
            discovery_error, transformed_baseline,
            "{}: discovery surface must carry the unsuffixed original error",
            case.name
        );
        assert!(
            !discovery_error.contains(" — step key `"),
            "{}: discovery blocked case must carry no suffix, got: {discovery_error}",
            case.name
        );
    }
}

#[test]
fn filter_candidate_nested_steps_blocked_and_control_eligible() {
    // The two fixtures differ ONLY by the nested `steps` key.
    assert_eq!(
        YAML_FILTER_CANDIDATE_WITH_STEPS,
        format!(
            "{}          steps:\n            - to: log:info\n",
            YAML_FILTER_CONTROL_NO_STEPS
        ),
        "the blocked candidate and eligible control must differ only by the `steps` key"
    );

    // Control (unknown field without nested steps): eligible + suffix.
    let control_direct = yaml_error(YAML_FILTER_CONTROL_NO_STEPS);
    assert_eq!(
        control_direct,
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_FILTER_CONTROL}")
    );
    assert_eq!(
        control_direct.matches(SUFFIX_FILTER_CONTROL).count(),
        1,
        "control must carry exactly one authored suffix, got: {control_direct}"
    );
    let control_env = matrix_env_error_message(MatrixFormat::Yaml, YAML_FILTER_CONTROL_NO_STEPS);
    assert_eq!(
        control_env,
        format!(
            "{}{}",
            matrix_inner_message(BASELINE_OPAQUE_YAML_STEPS),
            NAME_FREE_SUFFIX_FILTER_UNKNOWN_FIELD
        )
    );
    let control_discovery =
        matrix_discovery_error_field(MatrixFormat::Yaml, YAML_FILTER_CONTROL_NO_STEPS);
    assert_eq!(
        control_discovery,
        format!("{BASELINE_OPAQUE_YAML_STEPS}{NAME_FREE_SUFFIX_FILTER_UNKNOWN_FIELD}")
    );

    // Candidate (same unknown field AND non-empty `filter.steps`): blocked.
    let blocked_direct = yaml_error(YAML_FILTER_CANDIDATE_WITH_STEPS);
    assert_eq!(blocked_direct, BASELINE_OPAQUE_YAML_STEPS);
    assert!(
        !blocked_direct.contains(" — step key `"),
        "candidate with nested steps must carry no suffix, got: {blocked_direct}"
    );
    let blocked_env =
        matrix_env_error_message(MatrixFormat::Yaml, YAML_FILTER_CANDIDATE_WITH_STEPS);
    assert_eq!(
        blocked_env,
        matrix_inner_message(BASELINE_OPAQUE_YAML_STEPS)
    );
    let blocked_discovery =
        matrix_discovery_error_field(MatrixFormat::Yaml, YAML_FILTER_CANDIDATE_WITH_STEPS);
    assert_eq!(blocked_discovery, BASELINE_OPAQUE_YAML_STEPS);
}

#[test]
fn matrix_quiet_and_probe_paths_unchanged() {
    // The crate-private quiet twins are asserted in the in-crate modules
    // (`src/yaml.rs` `mod step_diagnostics_quiet_tests` and `src/json.rs`
    // `mod step_diagnostics_quiet_tests`, run under `cargo test -p camel-dsl
    // --lib`): those pin the exact original quiet/probe error with no suffix.
    // Here the SAME fixtures are cross-checked through public surfaces only.
    assert_eq!(QUIET_YAML_DOC, YAML_SCRIPT_UNKNOWN_LANG);
    assert_eq!(QUIET_JSON_DOC, JSON_SCRIPT_UNKNOWN_LANG);

    // The in-crate quiet baselines are the unchanged original errors.
    assert_eq!(BASELINE_QUIET_YAML_MESSAGE, BASELINE_OPAQUE_YAML_STEPS);
    assert_eq!(
        BASELINE_QUIET_JSON_MESSAGE,
        "Route error: JSON parse error: data did not match any variant of untagged enum RouteDslStep at line 1 column 80"
    );
    assert!(
        !BASELINE_QUIET_YAML_MESSAGE.contains(" — step key `"),
        "quiet YAML baseline must stay unsuffixed"
    );
    assert!(
        !BASELINE_QUIET_JSON_MESSAGE.contains(" — step key `"),
        "quiet JSON baseline must stay unsuffixed"
    );

    // Public direct surfaces reject the same documents with SourceAuthored
    // suffixes after the entire original error.
    let yaml_public = yaml_error(QUIET_YAML_DOC);
    assert_eq!(
        yaml_public,
        format!("{BASELINE_OPAQUE_YAML_STEPS}{SUFFIX_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(yaml_public.matches(SUFFIX_SCRIPT_UNKNOWN_LANG).count(), 1);
    let json_public = json_error(QUIET_JSON_DOC);
    assert_eq!(
        json_public,
        format!("{BASELINE_OPAQUE_JSON_UNKNOWN_LANG}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}")
    );
    assert_eq!(
        json_public.matches(SUFFIX_JSON_SCRIPT_UNKNOWN_LANG).count(),
        1
    );

    // Public env/discovery surfaces cross-check the same fixtures with the
    // name-free Substituted suffix.
    for (format, doc, baseline, name_free_suffix) in [
        (
            MatrixFormat::Yaml,
            QUIET_YAML_DOC,
            BASELINE_OPAQUE_YAML_STEPS,
            NAME_FREE_SUFFIX_SCRIPT_UNKNOWN_FIELD,
        ),
        (
            MatrixFormat::Json,
            QUIET_JSON_DOC,
            BASELINE_OPAQUE_JSON_UNKNOWN_LANG,
            NAME_FREE_SUFFIX_SCRIPT_UNKNOWN_FIELD,
        ),
    ] {
        let env_message = matrix_env_error_message(format, doc);
        assert_eq!(
            env_message,
            format!("{}{}", matrix_inner_message(baseline), name_free_suffix)
        );
        let discovery_error = matrix_discovery_error_field(format, doc);
        assert_eq!(discovery_error, format!("{baseline}{name_free_suffix}"));
    }
}

#[test]
fn source_without_language_lowering_message_unchanged() {
    let doc = YAML_SCRIPT_SOURCE_WITHOUT_LANGUAGE;
    // Direct parse surface: exact pinned lowering message, no suffix.
    let direct = yaml_error(doc);
    assert_eq!(direct, BASELINE_YAML_LOWERING);
    assert!(
        !direct.contains(" — step key `"),
        "lowering message must stay unchanged (no suffix), got: {direct}"
    );
    // Env entry surface: same original error, unsuffixed.
    let env_message = matrix_env_error_message(MatrixFormat::Yaml, doc);
    assert_eq!(env_message, matrix_inner_message(BASELINE_YAML_LOWERING));
    // Discovery surface: same original error, unsuffixed.
    let discovery_error = matrix_discovery_error_field(MatrixFormat::Yaml, doc);
    assert_eq!(discovery_error, BASELINE_YAML_LOWERING);
}

// --- Carried fixtures -------------------------------------------------------

#[test]
fn load_json_from_file_matrix_fixture_suffix_after_path_annotation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("matrix-bad.json");
    std::fs::write(&path, JSON_SCRIPT_UNKNOWN_LANG).expect("fixture write");
    let err = camel_dsl::json::load_json_from_file(&path)
        .err()
        .expect("malformed JSON matrix fixture must fail to load")
        .to_string();
    let path_annotation = format!(" (in {})", path.display());
    // The augment fires AFTER the `(in <path>)` annotation append: the
    // suffix lands after the entire annotated original error.
    let expected = format!(
        "{BASELINE_OPAQUE_JSON_UNKNOWN_LANG}{path_annotation}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}"
    );
    assert_eq!(
        err, expected,
        "load_json_from_file must append the suffix after the path annotation"
    );
    assert!(
        err.starts_with(BASELINE_OPAQUE_JSON_UNKNOWN_LANG),
        "original error must stay a prefix, got: {err}"
    );
    assert!(
        err.contains(&format!(
            "{path_annotation}{SUFFIX_JSON_SCRIPT_UNKNOWN_LANG}"
        )),
        "exact composition `... (in <path>) — step key ...` expected, got: {err}"
    );
    assert!(
        err.ends_with(SUFFIX_JSON_SCRIPT_UNKNOWN_LANG),
        "suffix must end the error, got: {err}"
    );
    assert_eq!(
        err.matches(SUFFIX_JSON_SCRIPT_UNKNOWN_LANG).count(),
        1,
        "expected exactly one suffix, got: {err}"
    );
}

#[test]
fn yaml_pre_scan_counterexample_byte_identical() {
    // YAML twin of `json_pre_scan_counterexample_byte_identical`: an unknown
    // key inside a `transacted:` block literally spells the canonical
    // untagged-step sentence; the pre-scan echoes it verbatim. The
    // parser-owned-prefix guard must NOT fire on that composition.
    let err = yaml_error(YAML_PRE_SCAN_ECHO_ADVERSARIAL);
    assert_eq!(
        err, BASELINE_YAML_PRE_SCAN_ECHO,
        "pre-scan echo must stay byte-identical to the baseline"
    );
    assert!(
        !err.contains(" — step key `"),
        "pre-scan output must carry no suffix, got: {err}"
    );
}
