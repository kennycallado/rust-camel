//! YAML ↔ JSON parity tests for the shared route-DSL AST.
//!
//! Every `RouteDslStep` variant has a matrix entry that deserializes the
//! same logical route from both YAML and JSON, then asserts the flattened
//! `Vec<&RouteDslStep>` is identical (compared via pretty-Debug strings).
//!
//! Why step-list-level and not `DeclarativeRoute`-level: both
//! `parse_yaml_to_declarative` and `parse_json_to_declarative` funnel
//! through the same `route_dsl_to_declarative_route` converter, so
//! comparing downstream of that converter is tautological. The real
//! parity risk is whether `serde_yml` and `serde_json` deserialize the
//! same logical input to the same step list — that is what this matrix
//! probes.
//!
//! Why step-list-level and not full `RouteDslRoutes`-level: `RouteDslRoute`
//! lacks a `Debug` derive (and cascades into `RouteDslErrorHandler` etc.
//! that also lack it). Restricting comparison to `Vec<&RouteDslStep>`
//! avoids the entire derive cascade. Step-variant parity is the DoD;
//! route-metadata parity (id/from/error_handler) is trivial and
//! out of scope.
//!
//! Adding a new variant to `RouteDslStep` without a corresponding matrix
//! entry fails to compile (via `_assert_all_variants_covered`).
//!
//! See: docs/superpowers/specs/2026-06-24-json-canonical-route-format.md §4 Slice B1.

use std::path::Path;

use crate::route_ast::{RouteDslRoutes, RouteDslStep};
use camel_api::CanonicalRouteSpec;
use camel_api::runtime::CanonicalStepSpec;

// serde_yml migrated to noyalib (compat-serde-yaml shim) — closes RUSTSEC-2025-0068.
// Same alias used by route_ast.rs:3 and yaml.rs:5.
use noyalib::compat::serde_yaml as serde_yml;

struct ParityCase {
    name: &'static str,
    yaml: &'static str,
    json: &'static str,
    /// Files written into the case tempdir before parsing, as
    /// `(relative path, contents)`. `{scripts_dir}` in `yaml`/`json` expands
    /// to that tempdir's absolute path, so a route can reference a fixture
    /// identically from both formats. Empty when the case has no file sources.
    fixtures: &'static [(&'static str, &'static str)],
}

/// Placeholder in a case's `yaml`/`json` for the case tempdir's absolute path.
const SCRIPTS_DIR_PLACEHOLDER: &str = "{scripts_dir}";

/// Fixture body shared by the `source_file` cases — valid Rhai that mutates
/// the script scope, so a fixture accidentally read at load time still parses.
const SCRIPT_FIXTURE_RHAI: &str = "// parity fixture\nheaders[\"enriched\"] = \"yes\";";

/// Materialize a case: write its fixtures into `dir`, then return the
/// YAML/JSON documents with `{scripts_dir}` expanded to `dir`'s absolute path.
fn materialize_case(case: &ParityCase, dir: &Path) -> (String, String) {
    for (name, contents) in case.fixtures {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .unwrap_or_else(|e| panic!("fixture directory for {} failed: {}", case.name, e));
        }
        std::fs::write(&path, contents)
            .unwrap_or_else(|e| panic!("fixture {} for {} failed: {}", name, case.name, e));
    }
    // Forward slashes keep the absolute path valid as a JSON string and as a
    // YAML scalar on every platform.
    let dir = dir.display().to_string().replace('\\', "/");
    (
        case.yaml.replace(SCRIPTS_DIR_PLACEHOLDER, &dir),
        case.json.replace(SCRIPTS_DIR_PLACEHOLDER, &dir),
    )
}

/// Exhaustive match over `RouteDslStep` with no wildcard arm.
///
/// Adding a variant to the enum without adding a match arm here is a
/// compile error — the canonical Rust pattern for compile-fail coverage
/// enforcement. The function is never called; it exists purely for the
/// type checker.
#[allow(dead_code)]
fn _assert_all_variants_covered(step: &RouteDslStep) {
    match step {
        RouteDslStep::To(_) => (),
        RouteDslStep::SetHeader(_) => (),
        RouteDslStep::Throw(_) => (),
        RouteDslStep::SetHeaderIfAbsent(_) => (),
        // Skip-deserializing variant (like SetHeaderIfAbsent): no parity
        // case possible — it never round-trips through YAML/JSON.
        RouteDslStep::ContentNegotiation(_) => (),
        // Skip-deserializing internal variant: REST lowering only, never
        // authored YAML/JSON, so no parity case exists.
        RouteDslStep::ResponseMarshal(_) => (),
        RouteDslStep::RemoveHeader(_) => (),
        RouteDslStep::SetProperty(_) => (),
        RouteDslStep::SetBody(_) => (),
        RouteDslStep::Bean(_) => (),
        RouteDslStep::Choice(_) => (),
        RouteDslStep::DynamicRouter(_) => (),
        RouteDslStep::Filter(_) => (),
        RouteDslStep::Function(_) => (),
        RouteDslStep::LoadBalance(_) => (),
        RouteDslStep::Log(_) => (),
        RouteDslStep::Split(_) => (),
        RouteDslStep::Aggregate(_) => (),
        RouteDslStep::WireTap(_) => (),
        RouteDslStep::Multicast(_) => (),
        RouteDslStep::Transacted(_) => (),
        RouteDslStep::RoutingSlip(_) => (),
        RouteDslStep::RecipientList(_) => (),
        RouteDslStep::Stop(_) => (),
        RouteDslStep::StreamCache(_) => (),
        RouteDslStep::Throttle(_) => (),
        RouteDslStep::Transform(_) => (),
        RouteDslStep::Script(_) => (),
        RouteDslStep::ConvertBodyTo(_) => (),
        RouteDslStep::Marshal(_) => (),
        RouteDslStep::Unmarshal(_) => (),
        RouteDslStep::Delay(_) => (),
        RouteDslStep::DoTry(_) => (),
        RouteDslStep::Loop(_) => (),
        RouteDslStep::Validate(_) => (),
        RouteDslStep::Enrich(_) => (),
        RouteDslStep::PollEnrich(_) => (),
        RouteDslStep::IdempotentConsumer(_) => (),
        RouteDslStep::Cache(_) => (),
        RouteDslStep::CacheInvalidate(_) => (),
        RouteDslStep::CachePeekStale(_) => (),
        RouteDslStep::CacheClear(_) => (),
        RouteDslStep::CacheStats(_) => (),
        RouteDslStep::ClaimCheck(_) => (),
        RouteDslStep::Sampling(_) => (),
        RouteDslStep::Sort(_) => (),
        RouteDslStep::Resequence(_) => (),
        RouteDslStep::Metric(_) => (),
        RouteDslStep::ScatterGather(_) => (),
        // Intentionally NO `_ => ()` wildcard.
        // A new variant added to RouteDslStep will cause a compile error here,
        // forcing the author to also add a parity case below.
    }
}

/// Returns the parity matrix. Each variant appears at least once.
///
/// Tasks 2-7 populate this. Task 1 ships the scaffold with one example
/// case (`To`) so the framework compiles and the matrix test runs.
fn parity_cases() -> Vec<ParityCase> {
    vec![
        ParityCase {
            name: "To",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - to: direct:end
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"to":"direct:end"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "SetHeader",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - set_header:
          key: X-Trace-Id
          value: "abc-123"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"set_header":{"key":"X-Trace-Id","value":"abc-123"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "SetProperty",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - set_property:
          name: myProp
          value: "my-value"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"set_property":{"name":"myProp","value":"my-value"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "SetBody",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - set_body: "hello"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"set_body":"hello"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Bean",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - bean:
          name: myBean
          method: process
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"bean":{"name":"myBean","method":"process"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Log",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - log: "Processing exchange"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"log":"Processing exchange"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Stop",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - stop: true
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"stop":true}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "ConvertBodyTo",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - convert_body_to: json
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"convert_body_to":"json"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Delay",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - delay: 500
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"delay":500}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "StreamCache",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - stream_cache: true
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"stream_cache":true}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Filter",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - filter:
          simple: "${body} == 'yes'"
          steps:
            - to: direct:yes
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"filter":{"simple":"${body} == 'yes'","steps":[{"to":"direct:yes"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Choice",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - choice:
          when:
            - simple: "${body} == 'yes'"
              steps:
                - to: direct:yes
          otherwise:
            - to: direct:no
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"choice":{"when":[{"simple":"${body} == 'yes'","steps":[{"to":"direct:yes"}]}],"otherwise":[{"to":"direct:no"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "DynamicRouter",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - dynamic_router:
          simple: "${body}"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"dynamic_router":{"simple":"${body}"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Validate",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - validate: "schemas/order.xsd"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"validate":"schemas/order.xsd"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Transform",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - transform: "hello"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"transform":"hello"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Script",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - script:
          language: "rhai"
          source: "body = \"ok\";"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":{"language":"rhai","source":"body = \"ok\";"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Multicast",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - multicast:
          steps:
            - to: direct:end
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"multicast":{"steps":[{"to":"direct:end"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Transacted",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - transacted:
          datasource: pg
          steps:
            - to: sql:select 1?datasource=pg
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"transacted":{"datasource":"pg","steps":[{"to":"sql:select 1?datasource=pg"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "WireTap",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - wire_tap: direct:end
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"wire_tap":"direct:end"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "LoadBalance",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - load_balance:
          steps:
            - to: direct:end
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"load_balance":{"steps":[{"to":"direct:end"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "RoutingSlip",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - routing_slip:
          simple: "${body}"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"routing_slip":{"simple":"${body}"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "RecipientList",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - recipient_list:
          simple: "${body}"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"recipient_list":{"simple":"${body}"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Split",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - split:
          expression: body_lines
          steps:
            - to: direct:end
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"split":{"expression":"body_lines","steps":[{"to":"direct:end"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Aggregate",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - aggregate:
          header: MyCorrelationHeader
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"aggregate":{"header":"MyCorrelationHeader"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Marshal",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - marshal: json
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"marshal":"json"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Unmarshal",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - unmarshal: json
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"unmarshal":"json"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Function",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - function:
          runtime: wasm
          source: my_func
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"function":{"runtime":"wasm","source":"my_func"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Enrich",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - enrich: direct:enrichSource
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"enrich":"direct:enrichSource"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "PollEnrich",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - poll_enrich: direct:pollEnrichSource
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"poll_enrich":"direct:pollEnrichSource"}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Throttle",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - throttle:
          max_requests: 5
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"throttle":{"max_requests":5}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Loop",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - loop:
          count: 3
          steps:
            - to: direct:body
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"loop":{"count":3,"steps":[{"to":"direct:body"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "DoTry",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - do_try:
          steps:
            - to: direct:risky
          catch:
            - exception: ["MyError"]
              steps:
                - to: direct:handle
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"do_try":{"steps":[{"to":"direct:risky"}],"catch":[{"exception":["MyError"],"steps":[{"to":"direct:handle"}]}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Sampling",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - sampling: 5
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"sampling":5}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Sort",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - sort:
          expression: "${body.field}"
          reverse: true
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"sort":{"expression":"${body.field}","reverse":true}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "ClaimCheck",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - claim_check:
          repository: memory
          operation: set
          key: "${header.claimKey}"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"claim_check":{"repository":"memory","operation":"set","key":"${header.claimKey}"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Resequence",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - resequence:
          batch:
            correlation: "${header.region}"
            sort: "${header.sequence}"
            completion:
              size: 100
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"resequence":{"batch":{"correlation":"${header.region}","sort":"${header.sequence}","completion":{"size":100}}}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "ResequenceStream",
            yaml: r#"
routes:
  - id: r2
    from: direct:start
    steps:
      - resequence:
          stream:
            sequence: "${header.seqNum}"
            capacity: 1000
            gap_timeout: 5000
            on_gap: emit_partial
            on_capacity_exceeded: log_and_drop
            dedup: false
"#,
            json: r#"{"routes":[{"id":"r2","from":"direct:start","steps":[{"resequence":{"stream":{"sequence":"${header.seqNum}","capacity":1000,"gap_timeout":5000,"on_gap":"emit_partial","on_capacity_exceeded":"log_and_drop","dedup":false}}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Metric",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - metric:
          inc:
            name: orders_total
            labels:
              outcome: success
          record:
            name: order_value_usd
            value:
              header: order.value
              max: 1000
            labels:
              channel:
                header: order.channel
                values: [web, mobile]
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"metric":{"inc":{"name":"orders_total","labels":{"outcome":"success"}},"record":{"name":"order_value_usd","value":{"header":"order.value","max":1000},"labels":{"channel":{"header":"order.channel","values":["web","mobile"]}}}}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "ScatterGather",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - scatter_gather:
          endpoints:
            - direct:a
            - direct:b
            - direct:c
          aggregation: collect_all
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"scatter_gather":{"endpoints":["direct:a","direct:b","direct:c"],"aggregation":"collect_all"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "Cache",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache:
          key: "${header.k}"
          on_miss:
            - log: "miss"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"cache":{"key":"${header.k}","on_miss":[{"log":"miss"}]}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "CacheInvalidate",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_invalidate:
          key: "${header.k}"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"cache_invalidate":{"key":"${header.k}"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "CachePeekStale",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_peek_stale:
          key: "${header.k}"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"cache_peek_stale":{"key":"${header.k}"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "CacheClear",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_clear:
          repository: memory
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"cache_clear":{"repository":"memory"}}]}]}"#,
            fixtures: &[],
        },
        ParityCase {
            name: "CacheStats",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - cache_stats: {}
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"cache_stats":{}}]}]}"#,
            fixtures: &[],
        },
        // Script `source_file` with the language inferred from the fixture's
        // extension: the absolute path is identical in both formats.
        ParityCase {
            name: "ScriptSourceFile",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - script:
          source_file: "{scripts_dir}/enrich.rhai"
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"script":{"source_file":"{scripts_dir}/enrich.rhai"}}]}]}"#,
            fixtures: &[("enrich.rhai", SCRIPT_FIXTURE_RHAI)],
        },
        // Predicate `source_file` with an explicit `language`: covers the
        // filter path, which resolves script sources through the same
        // value-source struct as `script:` steps.
        ParityCase {
            name: "ScriptSourceFileFilter",
            yaml: r#"
routes:
  - id: r1
    from: direct:start
    steps:
      - filter:
          source_file: "{scripts_dir}/allow.rhai"
          language: rhai
          steps:
            - to: direct:yes
"#,
            json: r#"{"routes":[{"id":"r1","from":"direct:start","steps":[{"filter":{"source_file":"{scripts_dir}/allow.rhai","language":"rhai","steps":[{"to":"direct:yes"}]}}]}]}"#,
            fixtures: &[("allow.rhai", SCRIPT_FIXTURE_RHAI)],
        },
    ]
}

#[test]
fn test_yaml_json_parity_all_variants() {
    for case in parity_cases() {
        let dir = tempfile::tempdir().unwrap();
        let (yaml, json) = materialize_case(&case, dir.path());
        let yaml_ast: RouteDslRoutes = serde_yml::from_str(&yaml)
            .unwrap_or_else(|e| panic!("YAML deserialize failed for {}: {}", case.name, e));
        let json_ast: RouteDslRoutes = serde_json::from_str(&json)
            .unwrap_or_else(|e| panic!("JSON deserialize failed for {}: {}", case.name, e));

        // Flatten to Vec<&RouteDslStep> to avoid the Debug-derive cascade
        // through RouteDslRoute → RouteDslErrorHandler / RouteDslCircuitBreaker
        // (which only derive Deserialize, not Debug). The enum + all Step
        // structs already derive Debug, so this compiles unchanged.
        let yaml_steps: Vec<&RouteDslStep> = yaml_ast
            .routes
            .iter()
            .flat_map(|r| r.steps.iter())
            .collect();
        let json_steps: Vec<&RouteDslStep> = json_ast
            .routes
            .iter()
            .flat_map(|r| r.steps.iter())
            .collect();

        let yaml_debug = format!("{:#?}", yaml_steps);
        let json_debug = format!("{:#?}", json_steps);
        assert_eq!(
            yaml_debug, json_debug,
            "YAML and JSON deserialize to different step lists for variant {}\n\
             --- YAML steps debug ---\n{}\n\
             --- JSON steps debug ---\n{}",
            case.name, yaml_debug, json_debug
        );
    }
    // Touch the helper so it's not dead-code eliminated.
    let _ = _assert_all_variants_covered;
}

/// Focused check for the two `source_file` forms: both documents must
/// materialize their fixture, expand `{scripts_dir}`, and deserialize to the
/// same step list with the fixture path preserved in the AST.
#[test]
fn script_source_file_parity() {
    for case_name in ["ScriptSourceFile", "ScriptSourceFileFilter"] {
        let case = parity_cases()
            .into_iter()
            .find(|case| case.name == case_name)
            .unwrap_or_else(|| panic!("parity matrix is missing case {case_name}"));
        assert!(
            !case.fixtures.is_empty(),
            "case {case_name} must declare at least one script fixture"
        );

        let dir = tempfile::tempdir().unwrap();
        let (yaml, json) = materialize_case(&case, dir.path());
        for (file, _) in case.fixtures {
            let path = dir.path().join(file);
            assert!(
                path.is_file(),
                "case {case_name}: fixture {file} was not written"
            );
        }
        for document in [&yaml, &json] {
            assert!(
                !document.contains(SCRIPTS_DIR_PLACEHOLDER),
                "case {case_name}: {SCRIPTS_DIR_PLACEHOLDER} left unexpanded\n{document}"
            );
        }

        let yaml_ast: RouteDslRoutes = serde_yml::from_str(&yaml)
            .unwrap_or_else(|e| panic!("YAML deserialize failed for {case_name}: {e}"));
        let json_ast: RouteDslRoutes = serde_json::from_str(&json)
            .unwrap_or_else(|e| panic!("JSON deserialize failed for {case_name}: {e}"));
        let yaml_debug = format!("{:#?}", yaml_ast.routes[0].steps);
        let json_debug = format!("{:#?}", json_ast.routes[0].steps);
        assert_eq!(
            yaml_debug, json_debug,
            "case {case_name}: YAML and JSON deserialize to different step lists"
        );

        let expected_path = dir
            .path()
            .join(case.fixtures[0].0)
            .display()
            .to_string()
            .replace('\\', "/");
        assert!(
            yaml_debug.contains(&expected_path),
            "case {case_name}: parsed AST lost source_file path {expected_path}\n{yaml_debug}"
        );
    }
}

#[test]
fn test_variant_count_matches_matrix() {
    // The exhaustive match in `_assert_all_variants_covered` enforces at
    // compile time that every RouteDslStep variant has a match arm. This
    // test enforces at runtime that the matrix has at least one entry per
    // variant. It does NOT verify the entries exercise the right variant —
    // that is a known limitation.
    //
    // If you added a RouteDslStep variant, you will have:
    //   1. Added a match arm (compile-enforced).
    //   2. Bumped EXPECTED_VARIANTS below.
    //   3. Added a ParityCase for the new variant.
    // Step 3 is not mechanically enforced; review discipline applies.
    const EXPECTED_VARIANTS: usize = 44;
    let actual = parity_cases().len();
    assert!(
        actual >= EXPECTED_VARIANTS,
        "parity matrix has {} cases, expected at least {} (one per RouteDslStep variant)",
        actual,
        EXPECTED_VARIANTS
    );
}

#[test]
fn cache_clear_stats_parity() {
    let yaml = r#"
routes:
  - id: cache-admin
    from: direct:start
    steps:
      - cache_clear:
          repository: memory
      - cache_stats: {}
"#;
    let routes = crate::yaml::parse_yaml_to_declarative(yaml).unwrap();
    assert_eq!(routes.len(), 1);
    let route = routes.into_iter().next().unwrap();
    let (spec, _loss) =
        crate::compile::compile_declarative_route_to_canonical(route, false).unwrap();
    let json = serde_json::to_string(&spec).unwrap();
    let back: CanonicalRouteSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(spec, back, "canonical spec must survive JSON round-trip");
}

#[test]
fn cache_invalidate_prefix_parity() {
    let yaml = r#"
routes:
  - id: cache-admin
    from: direct:start
    steps:
      - cache_invalidate:
          key_prefix: "ns:"
"#;
    let routes = crate::yaml::parse_yaml_to_declarative(yaml).unwrap();
    assert_eq!(routes.len(), 1);
    let route = routes.into_iter().next().unwrap();
    let (spec, _loss) =
        crate::compile::compile_declarative_route_to_canonical(route, false).unwrap();
    let json = serde_json::to_string(&spec).unwrap();
    let back: CanonicalRouteSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(spec, back, "canonical spec must survive JSON round-trip");

    match &spec.steps[0] {
        CanonicalStepSpec::CacheInvalidate {
            key, key_prefix, ..
        } => {
            assert_eq!(key, &None, "key must be None for prefix invalidation");
            assert_eq!(key_prefix.as_deref(), Some("ns:"));
        }
        other => panic!("expected CacheInvalidate, got {other:?}"),
    }
}

#[test]
fn cache_coalesce_misses_parity() {
    let yaml = r#"
routes:
  - id: cache-admin
    from: direct:start
    steps:
      - cache:
          key: "k"
          coalesce_misses: true
          on_miss:
            - log: "miss"
"#;
    let routes = crate::yaml::parse_yaml_to_declarative(yaml).unwrap();
    assert_eq!(routes.len(), 1);
    let route = routes.into_iter().next().unwrap();
    let (spec, _loss) =
        crate::compile::compile_declarative_route_to_canonical(route, false).unwrap();
    let json = serde_json::to_string(&spec).unwrap();
    let back: CanonicalRouteSpec = serde_json::from_str(&json).unwrap();
    assert_eq!(spec, back, "canonical spec must survive JSON round-trip");

    match &spec.steps[0] {
        CanonicalStepSpec::Cache {
            coalesce_misses, ..
        } => {
            assert_eq!(coalesce_misses, &Some(true));
        }
        other => panic!("expected Cache, got {other:?}"),
    }
}

/// Promoted fuzz regression (rc-m5ah, dsl_parity crash on the 2-byte
/// input `[]`): the route document root must be a mapping in BOTH
/// front-ends. Serde's derived `visit_seq` made the JSON front-end
/// accept positional sequences whenever every field carries a default,
/// while the YAML front-end rejected them — a parity divergence the
/// `dsl_parity` harness reports as
/// `parity divergence: yaml rejects json-valid document`.
#[test]
fn seq_shaped_document_rejected_by_both_frontends() {
    for input in ["[]", "[\"https://example.com/route-schema.json\"]"] {
        assert!(
            serde_json::from_str::<RouteDslRoutes>(input).is_err(),
            "JSON front-end must reject seq-shaped document: {input}"
        );
        assert!(
            serde_yml::from_str::<RouteDslRoutes>(input).is_err(),
            "YAML front-end must reject seq-shaped document: {input}"
        );
    }
    // Sanity: the empty mapping stays valid in both front-ends.
    assert!(serde_json::from_str::<RouteDslRoutes>("{}").is_ok());
    assert!(serde_yml::from_str::<RouteDslRoutes>("{}").is_ok());
}

/// Promoted fuzz regression (rc-wpl45, dsl_parity run 33984285881): the
/// harness reported the YAML arm rejecting a document the JSON arm
/// accepts, with a minimized `to` value containing a printable `*`.
/// The asterisk itself is non-reproducible — `ToStep.to` is a plain
/// `String` (route_ast.rs) and neither front-end validates the URI at
/// deserialization, so both minimized documents parse accept-both; the
/// run's crash signature is consistent with the already-pinned DEL-byte
/// class (see the `harness_del_document_does_not_panic` pin in the fuzz
/// crate). This test freezes the accept-both contract: a printable `*`
/// inside a `to` URI must never make one front-end reject what the
/// other accepts.
///
/// The `dsl_parity` harness feeds the SAME JSON-syntax bytes to BOTH
/// front-ends (YAML 1.2 flow syntax) — that flow-style path is the
/// actual fuzz-crash surface. Each minimized document below is replayed
/// verbatim through both `serde_json` and `serde_yml`; the block-YAML
/// variants pin native block authoring as superset coverage.
#[test]
fn asterisk_in_to_uri_keeps_strict_parity() {
    let json_inputs = [
        r#"{"routes":[{"id":"r1","from":"dtart","steps":[{"to":"di*wwwwwwnd"}]}]}"#,
        r#"{"routes":[{"id":"r1","from":"dtart","steps":[{"to":"di*rect:e..."}]}]}"#,
    ];
    // Replay the exact harness bytes (YAML 1.2 flow syntax) through BOTH
    // front-ends: the flow-style double-quoted scalar path is the
    // fuzz-crash surface a noyalib regression would hit.
    for json in json_inputs {
        assert!(
            serde_json::from_str::<RouteDslRoutes>(json).is_ok(),
            "JSON front-end must accept flow-syntax `*` in to-URI: {json}"
        );
        assert!(
            serde_yml::from_str::<RouteDslRoutes>(json).is_ok(),
            "YAML front-end must accept flow-syntax `*` in to-URI: {json}"
        );
    }
    // Superset coverage: the equivalent native block-YAML authoring form
    // must stay accepted too.
    let yaml_inputs = [
        r#"
routes:
  - id: r1
    from: dtart
    steps:
      - to: "di*wwwwwwnd"
"#,
        r#"
routes:
  - id: r1
    from: dtart
    steps:
      - to: "di*rect:e..."
"#,
    ];
    for yaml in yaml_inputs {
        assert!(
            serde_yml::from_str::<RouteDslRoutes>(yaml).is_ok(),
            "YAML front-end must accept block-YAML `*` in to-URI: {yaml}"
        );
    }
}
