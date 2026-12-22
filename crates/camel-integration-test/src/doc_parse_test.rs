//! Scenario document parser tests (ADR-0069 sections 1-2).
//!
//! Unit-test module of the lib target, declared in `src/lib.rs` under
//! `#[cfg(test)]`; `cargo test -p camel-integration-test --lib` runs
//! these tests and nothing else. Most tests are path-based: they write
//! a temporary `.test.yaml` document and parse it through
//! [`crate::parse_scenario_document`]. Matcher-grammar tests call the
//! in-crate `expectation_from_value` parser directly (shared dual
//! grammar, same verb set as the path-based readers).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use camel_matchers::{RequestShape, expectation_matches};
use serde_json::json;

use crate::document::{
    RowsExpectation, expectation_from_value, is_http_token, sql_expectation_from_value,
    sql_query_lacks_order_by,
};
use crate::{
    CountBound, DocError, Expectation, PartnerExpectation, Provisioning, RedisTarget, RedisType,
    ScenarioAction, ScenarioDocument, ScenarioTarget, ValidateExpectation, parse_scenario_document,
};

/// Writes `text` to a fresh temporary `case.test.yaml` and parses it.
fn parse_case(text: &str) -> Result<ScenarioDocument, DocError> {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("case.test.yaml");
    std::fs::write(&path, text).expect("write case file");
    parse_scenario_document(&path)
}

#[test]
fn mixed_vocabulary_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
inputs:
- to: direct:start
  body: hello
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::MixedVocabulary { .. }),
        "expected MixedVocabulary, got {err}"
    );
    assert!(
        err.to_string().contains("doc-validation"),
        "error must name the doc-validation class: {err}"
    );
}

/// rc-rbde1: `routeFiles`/`routeFilesFromRoot` entries are literal
/// file paths, not glob patterns — the boot delegates to route
/// discovery, which glob-interprets its patterns, so a metacharacter
/// entry would be silently reinterpreted (a literal `route?.yaml`
/// also matches sibling `routeX.yaml`; a literal `route[abc].yaml`
/// matches nothing and contributes zero routes). Rejected at load,
/// naming the entry; there is no escape syntax.
#[test]
fn route_files_glob_metacharacters_rejected() {
    let err = parse_case(
        r#"
routeFiles: [route?.yaml]
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::RouteFilesGlobMetacharacters { .. }),
        "expected RouteFilesGlobMetacharacters, got {err}"
    );
    assert!(
        err.to_string().contains("route?.yaml"),
        "error must name the declared entry: {err}"
    );
    assert!(
        err.to_string().contains("doc-validation"),
        "error must name the doc-validation class: {err}"
    );
}

/// The from-root arm rejects the same metacharacter class (rc-rbde1).
#[test]
fn route_files_from_root_glob_metacharacters_rejected() {
    let err = parse_case(
        r#"
routeFilesFromRoot: [routes/*.yaml]
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::RouteFilesGlobMetacharacters { .. }),
        "expected RouteFilesGlobMetacharacters, got {err}"
    );
    assert!(
        err.to_string().contains("routes/*.yaml"),
        "error must name the declared entry: {err}"
    );
}

/// Every metacharacter of the rejected set (`* ? [ ] { }`) is
/// rejected on its own, in any position of the entry (rc-rbde1).
/// Block-sequence style: an entry containing `[` cannot round-trip
/// YAML flow sequences (`[a[b.yaml]` is a flow-syntax error before
/// the gate ever sees it).
#[test]
fn route_files_glob_metacharacter_set_complete() {
    for entry in [
        "a*b.yaml", "a?b.yaml", "a[b.yaml", "a]b.yaml", "a{b.yaml", "a}b.yaml",
    ] {
        let text = format!("routeFiles:\n  - {entry}\nscenario:\n- sleep:\n    duration: 1s\n");
        let err = match parse_case(&text) {
            Ok(_) => panic!("entry `{entry}` must be rejected"),
            Err(err) => err,
        };
        assert!(
            matches!(err, DocError::RouteFilesGlobMetacharacters { .. }),
            "entry `{entry}`: expected RouteFilesGlobMetacharacters, got {err}"
        );
    }
}

/// Regression pin: entries free of glob metacharacters keep parsing —
/// the gate rejects only the metacharacter class, never plain paths
/// (rc-rbde1).
#[test]
fn route_files_without_metacharacters_still_parse() {
    parse_case(
        r#"
routeFiles: [routes.yaml, nested/dir/routes.v2.yaml]
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect("metacharacter-free entries must keep parsing");
}

#[test]
fn empty_scenario_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario: []
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::Validation { .. }),
        "expected Validation, got {err}"
    );
    let display = err.to_string();
    assert!(
        display.contains("doc-validation"),
        "error must name the doc-validation class: {display}"
    );
    assert!(
        display.contains("scenario"),
        "error must name the `scenario` section: {display}"
    );
}

#[test]
fn scenario_with_expects_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
expects:
  mock:result:
    count: 1
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::MixedVocabulary { .. }),
        "expected MixedVocabulary, got {err}"
    );
}

#[test]
fn receive_without_deadline_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
- receive:
    from: http://127.0.0.1:18080/hook
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("deadline"),
                "message must name the missing deadline: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn invalid_send_deadline_is_load_error() {
    let err = parse_case(
        r#"
sendDeadline: soon
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "the section, not an action, failed");
            assert!(
                message.contains("sendDeadline"),
                "message must name the `sendDeadline` field: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn send_method_explicit_put_resolves() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
    method: PUT
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Send { method, .. } => {
            assert_eq!(method, "PUT", "explicit method must resolve verbatim");
        }
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn send_method_inferred_post_with_body() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: http://127.0.0.1:9999/hook
    body: hello
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Send { method, .. } => {
            assert_eq!(method, "POST", "a send with a body infers POST");
        }
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn send_method_inferred_get_bodyless() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: http://127.0.0.1:9999/hook
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Send { method, .. } => {
            assert_eq!(method, "GET", "a bodyless send infers GET");
        }
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn send_method_lowercase_normalizes() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: http://127.0.0.1:9999/hook
    method: delete
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Send { method, .. } => {
            assert_eq!(method, "DELETE", "method must normalize to uppercase");
        }
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn send_method_invalid_token_is_doc_validation() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
    method: "P UT"
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("HTTP method name"),
                "message must name the HTTP method name requirement: {message}"
            );
            assert!(
                message.contains("P UT"),
                "message must name the offending value: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
    assert!(
        rendered.contains("doc-validation"),
        "rendered error must name the doc-validation class: {rendered}"
    );
}

#[test]
fn send_method_token_predicate_accepts_and_rejects() {
    for accepted in ["PUT", "X-Custom", "PATCH2"] {
        assert!(
            is_http_token(accepted),
            "predicate must accept `{accepted}`"
        );
    }
    for rejected in ["", "P UT", "PUT/", "put;", "café"] {
        assert!(
            !is_http_token(rejected),
            "predicate must reject `{rejected}`"
        );
    }
}

#[test]
fn scenario_with_env_accepted() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
env:
  HTTP_PORT: "18080"
"#,
    )
    .expect("parse must succeed");
    let env = doc.env.expect("env map must be present");
    assert_eq!(
        env.get("HTTP_PORT").map(String::as_str),
        Some("18080"),
        "env map must carry HTTP_PORT"
    );
}

#[test]
fn expect_reply_on_partner_send_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: http://127.0.0.1:9999/hook
    expectReply:
      contains: x
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::ExpectReplyOnUnsupportedSend { index, scheme } => {
            assert_eq!(index, 0, "error must name the action index");
            assert_eq!(scheme.as_str(), "http", "error must name the send's scheme");
        }
        other => panic!("expected ExpectReplyOnUnsupportedSend, got {other}"),
    }
    assert!(
        rendered.contains("scenario[0]"),
        "rendered error must name the action index: {rendered}"
    );
    assert!(
        rendered.contains("http"),
        "rendered error must name the scheme: {rendered}"
    );
    assert!(
        rendered.contains("expectReply"),
        "rendered error must name the literal `expectReply` field: {rendered}"
    );
    assert!(
        rendered.contains("doc-validation"),
        "rendered error must name the doc-validation class: {rendered}"
    );
}

#[test]
fn expect_reply_on_fake_send_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: fake:orders
    expectReply:
      contains: x
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::ExpectReplyOnUnsupportedSend { index, ref scheme } => {
            assert_eq!(index, 0, "error must name the action index");
            assert_eq!(scheme.as_str(), "fake", "error must name the send's scheme");
        }
        other => panic!("expected ExpectReplyOnUnsupportedSend, got {other}"),
    }
    assert!(
        err.to_string().contains("expectReply"),
        "rendered error must name the literal `expectReply` field: {err}"
    );
}

#[test]
fn expect_reply_on_schemeless_send_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: orders
    expectReply:
      contains: x
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::ExpectReplyOnUnsupportedSend { index, .. } => {
            assert_eq!(index, 0, "error must name the action index");
        }
        other => panic!("expected ExpectReplyOnUnsupportedSend, got {other}"),
    }
    assert!(
        rendered.contains("no scheme"),
        "a scheme-less reference must render an explicit phrase, not an\
         empty or pseudo scheme name: {rendered}"
    );
}

#[test]
fn reserved_provisioning_rejected() {
    for value in ["testcontainer", "user-provided"] {
        let text = format!(
            r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:9999/hook
      provisioning: {value}
"#
        );
        let err = parse_case(&text).expect_err("parse must fail");
        let rendered = err.to_string();
        match err {
            DocError::UnsupportedProvisioning {
                value: seen,
                endpoint,
            } => {
                assert_eq!(seen, value, "error must name the reserved value");
                assert_eq!(
                    endpoint, "http://127.0.0.1:9999/hook",
                    "error must name the endpoint"
                );
            }
            other => panic!("expected UnsupportedProvisioning, got {other}"),
        }
        assert!(
            rendered.contains(value),
            "rendered error must name the value: {rendered}"
        );
    }
}

#[test]
fn inline_routes_rejected_at_load() {
    let err = parse_case(
        r#"
routes:
  - id: inline-route
    from: direct:start
    steps:
      - to: log:info
scenario:
  - sleep:
      duration: 1s
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::InlineRoutesRejected),
        "expected InlineRoutesRejected, got {err}"
    );
    let display = err.to_string();
    assert!(
        display.contains("routeFiles"),
        "error must direct the author to `routeFiles`: {display}"
    );
    assert!(
        display.contains("doc-validation"),
        "error must name the doc-validation class: {display}"
    );
}

#[test]
fn harness_provisioning_direct_bindvar_rejected_at_load() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: direct:start
      provisioning: harness
      bindVar: P
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::ProvisioningWithoutAuthority {
            endpoint,
            ref_scheme,
        } => {
            assert_eq!(
                endpoint, "direct:start",
                "error must name the endpoint: {endpoint}"
            );
            assert_eq!(ref_scheme, "direct", "error must name the ref scheme");
        }
        other => panic!("expected ProvisioningWithoutAuthority, got {other}"),
    }
    assert!(
        rendered.contains("direct:start"),
        "rendered error must name the endpoint: {rendered}"
    );
    assert!(
        rendered.contains("direct"),
        "rendered error must name the scheme: {rendered}"
    );
    assert!(
        rendered.contains("bindVar"),
        "rendered error must name the missing bound authority: {rendered}"
    );
}

#[test]
fn harness_provisioning_fake_without_bindvar_loads() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: fake:x
      provisioning: harness
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Send { to, .. } => {
            assert_eq!(to.endpoint, "fake:x", "endpoint must parse verbatim");
            assert_eq!(
                to.provisioning,
                Some(Provisioning::Harness),
                "harness provisioning must parse"
            );
            assert!(to.bind_var.is_none(), "no bindVar was declared");
        }
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn validate_last_received_target_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: http://127.0.0.1:9999/hook
    expectation:
      equals: ok
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Validate {
            target,
            expectation,
            ..
        } => {
            match target {
                ScenarioTarget::LastReceived(endpoint) => assert_eq!(
                    endpoint.endpoint, "http://127.0.0.1:9999/hook",
                    "target must keep the endpoint reference"
                ),
                other => panic!("expected LastReceived, got {other:?}"),
            }
            assert_eq!(
                expectation,
                &ValidateExpectation::Message(Expectation::Equals(camel_api::Value::String(
                    "ok".into()
                ))),
                "expectation must parse as a literal equals"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn validate_variable_target_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      variable: AUTH_TOKEN
    expectation:
      regex: "^Bearer .+$"
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Validate {
            target,
            expectation,
            ..
        } => {
            assert_eq!(
                target,
                &ScenarioTarget::Variable("AUTH_TOKEN".to_string()),
                "target must parse as a scenario variable"
            );
            assert_eq!(
                expectation,
                &ValidateExpectation::Message(Expectation::Regex("^Bearer .+$".to_string())),
                "expectation must parse as a regex matcher"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn invalid_regex_rejected_at_load() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      variable: AUTH_TOKEN
    expectation:
      regex: "[unclosed"
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::Validation { index, ref message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("regex"),
                "message must name the regex problem: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
    assert!(
        rendered.contains("doc-validation"),
        "rendered error must name the doc-validation class: {rendered}"
    );
}

#[test]
fn reserved_env_key_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:9999/hook
      provisioning: harness
      bindVar: PARTNER
env:
  PARTNER: http://127.0.0.1:9999
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::ReservedEnvKey { key, endpoint } => {
            assert_eq!(key, "PARTNER", "error must name the reserved key");
            assert_eq!(
                endpoint, "http://127.0.0.1:9999/hook",
                "error must name the endpoint that reserved the key"
            );
        }
        other => panic!("expected ReservedEnvKey, got {other}"),
    }
}

// -------------------------------------------------------------------------
// Partner validate grammar (task 2.1)
// -------------------------------------------------------------------------

#[test]
fn partner_target_with_count_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
      bindVar: PARTNER_URL
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 3
      method: POST
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match action {
        ScenarioAction::Validate {
            target,
            expectation,
            deadline,
            ..
        } => {
            match target {
                ScenarioTarget::Partner(endpoint) => assert_eq!(
                    endpoint.endpoint, "http://127.0.0.1:0/order",
                    "target must keep the partner endpoint reference"
                ),
                other => panic!("expected Partner, got {other:?}"),
            }
            assert_eq!(
                expectation,
                &ValidateExpectation::Partner(PartnerExpectation {
                    bound: CountBound::Exact(3),
                    method: Some("POST".to_string()),
                    path: None,
                    query: None,
                    requests: None,
                }),
                "expectation must parse as a partner count with a method filter"
            );
            assert!(deadline.is_none(), "absent deadline means one snapshot");
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn undeclared_partner_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
- validate:
    target:
      partner: http://127.0.0.1:9999/nowhere
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("http://127.0.0.1:9999/nowhere"),
                "message must name the unmatched URI: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
    assert!(
        rendered.contains("doc-validation"),
        "rendered error must name the doc-validation class: {rendered}"
    );
}

#[test]
fn object_form_partner_target_parses_with_bind_var() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://upstream/tiles
      provisioning: harness
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
        provisioning: harness
        bindVar: upstream
    expectation:
      count: 1
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match action {
        ScenarioAction::Validate { target, .. } => match target {
            ScenarioTarget::Partner(endpoint) => {
                assert_eq!(
                    endpoint.endpoint, "http://upstream/tiles",
                    "target must keep the partner endpoint reference"
                );
                assert_eq!(
                    endpoint.provisioning,
                    Some(Provisioning::Harness),
                    "object form must carry harness provisioning"
                );
                assert_eq!(
                    endpoint.bind_var.as_deref(),
                    Some("upstream"),
                    "object form must carry the bindVar"
                );
            }
            other => panic!("expected Partner, got {other:?}"),
        },
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn object_form_partner_self_declares_with_partners_entry() {
    parse_case(
        r#"
routeFiles: [routes.yaml]
partners:
  http://upstream/tiles:
  - response:
      status: 200
scenario:
- send:
    to: direct:start
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
        provisioning: harness
    expectation:
      count: 1
"#,
    )
    .expect(
        "parse must succeed: the object-form target self-declares \
         through its `partners:` entry",
    );
}

#[test]
fn partners_key_typo_rejected_at_parse() {
    // The reverse cross-check (bd rc-ilqg): a `partners:` key no
    // wired harness `http` endpoint reference declares is a load
    // error in the parser itself — library callers get the same
    // rejection the CLI driver used to own. `:0/order` is a typo of
    // the declared `:0/orders`.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/orders
      provisioning: harness
partners:
  http://127.0.0.1:0/order:
  - method: POST
    response:
      status: 201
"#,
    )
    .expect_err("parse must fail on the typo'd partners key");
    match err {
        DocError::Validation { index, ref message } => {
            assert_eq!(index, 0, "section-level error: {message}");
            assert!(
                message.contains("http://127.0.0.1:0/order"),
                "error must name the unmatched key: {message}"
            );
            assert!(
                message.contains("no wired harness `http` endpoint"),
                "error must teach the cross-check rule: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    let display = err.to_string();
    assert!(
        display.contains("doc-validation"),
        "error must name the doc-validation class: {display}"
    );
}

#[test]
fn bare_map_partner_without_provisioning_is_not_self_declaration() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
partners:
  http://upstream/tiles:
  - response:
      status: 200
scenario:
- send:
    to: direct:start
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
        provisioning: harness
        bindVar: upstream
    expectation:
      count: 1
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 2, "error must name the bare-map action index");
            assert!(
                message.contains("http://upstream/tiles"),
                "message must name the unmatched URI: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn object_form_partner_without_partners_entry_requires_send_receive() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
        provisioning: harness
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("http://upstream/tiles"),
                "message must name the unmatched URI: {message}"
            );
            assert!(
                message.contains("partners:"),
                "message must teach the `partners:` escape: {message}"
            );
            assert!(
                message.contains("provisioning"),
                "message must teach the `provisioning: harness` escape: {message}"
            );
            assert!(
                message.contains("send"),
                "message must teach the `send`/`receive` declaration escape: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn non_http_partner_scheme_is_not_self_declaration() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
partners:
  https://upstream/tiles:
  - response:
      status: 200
scenario:
- send:
    to: direct:start
- validate:
    target:
      partner:
        endpoint: https://upstream/tiles
        provisioning: harness
        bindVar: upstream
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("https://upstream/tiles"),
                "message must name the unmatched URI: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn validate_partner_bind_var_reserves_env_key() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
env:
  upstream: http://anywhere
scenario:
- send:
    to:
      endpoint: http://upstream/tiles
      provisioning: harness
- validate:
    target:
      partner:
        endpoint: http://upstream/tiles
        provisioning: harness
        bindVar: upstream
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::ReservedEnvKey { key, endpoint } => {
            assert_eq!(key, "upstream", "error must name the reserved key");
            assert_eq!(
                endpoint, "http://upstream/tiles",
                "error must name the endpoint that reserved the key"
            );
        }
        other => panic!("expected ReservedEnvKey, got {other}"),
    }
}

#[test]
fn deadline_on_lastreceived_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: http://127.0.0.1:9999/hook
    expectation:
      equals: ok
    deadline: 5s
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("deadline"),
                "message must name `deadline`: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_missing_bound_fails() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      method: POST
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("count") && message.contains("atLeast"),
                "message must name the bound forms: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn negative_count_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: -1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("count"),
                "message must name `count`: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn unknown_expectation_field_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation: {count: 1, duration: 5s}
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("duration"),
                "message must name the unknown field `duration`: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn unparseable_deadline_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 1
    deadline: 5x
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("deadline"),
                "message must name `deadline`: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn elapsed_at_least_parses_on_last_received() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: http://127.0.0.1:9999/hook
    expectation:
      equals: ok
    elapsedAtLeast: 250ms
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Validate {
            elapsed_at_least, ..
        } => {
            assert_eq!(
                *elapsed_at_least,
                Some(Duration::from_millis(250)),
                "elapsedAtLeast must parse as a humantime duration"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn elapsed_at_least_on_partner_target_fails() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 1
    elapsedAtLeast: 1s
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("elapsedAtLeast"),
                "message must name `elapsedAtLeast`: {message}"
            );
            assert!(
                message.contains("lastReceived"),
                "message must name the only valid target kind: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn elapsed_at_least_unparseable_fails() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: http://127.0.0.1:9999/hook
    expectation:
      equals: ok
    elapsedAtLeast: not-a-duration
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("elapsedAtLeast") && message.contains("not-a-duration"),
                "message must name the field and the value: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_count_mixed_with_at_least_fails() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 2
      atLeast: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("count") && message.contains("atLeast"),
                "message must name both exclusive keys: {message}"
            );
            assert!(
                message.contains("exclusive"),
                "message must name the keys as exclusive: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_two_path_filters_fail() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 1
      path: /a
      pathContains: b
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("path") && message.contains("pathContains"),
                "message must name both path keys: {message}"
            );
            assert!(
                message.contains("exclusive"),
                "message must name the path keys as exclusive: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_invalid_path_matches_fails() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 1
      pathMatches: "([unclosed"
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("([unclosed"),
                "message must name the invalid pattern: {message}"
            );
            assert!(
                message.contains("regex"),
                "message must name the regex problem: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_query_non_string_value_fails() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      atLeast: 1
      query: {a: 1}
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("query") && message.contains("`a`"),
                "message must name `query` and the offending key `a`: {message}"
            );
            assert!(
                message.contains("string"),
                "message must name the string-value requirement: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_at_least_non_integer_fails() {
    for value in ["-1", "1.5"] {
        let text = format!(
            r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      atLeast: {value}
"#
        );
        let err = parse_case(&text).expect_err("parse must fail");
        match err {
            DocError::Validation { index, message } => {
                assert_eq!(index, 1, "error must name the action index");
                assert!(
                    message.contains("atLeast"),
                    "message must name `atLeast`: {message}"
                );
                assert!(
                    message.contains("non-negative integer"),
                    "message must name the non-negative-integer requirement: {message}"
                );
            }
            other => panic!("expected Validation, got {other}"),
        }
    }
}

#[test]
fn partner_at_least_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      atLeast: 3
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match action {
        ScenarioAction::Validate { expectation, .. } => {
            assert_eq!(
                expectation,
                &ValidateExpectation::Partner(PartnerExpectation {
                    bound: CountBound::AtLeast(3),
                    method: None,
                    path: None,
                    query: None,
                    requests: None,
                }),
                "expectation must parse as an at-least bound"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn partner_range_parses_and_inverted_fails() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      atLeast: 2
      atMost: 4
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match &action {
        ScenarioAction::Validate { expectation, .. } => {
            assert_eq!(
                expectation,
                &ValidateExpectation::Partner(PartnerExpectation {
                    bound: CountBound::Range(2, 4),
                    method: None,
                    path: None,
                    query: None,
                    requests: None,
                }),
                "atLeast+atMost must combine into a range bound"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
    let inverted = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      atLeast: 4
      atMost: 3
"#,
    )
    .expect_err("inverted range must fail");
    match inverted {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("4") && message.contains("3"),
                "message must name both bound values: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

// -------------------------------------------------------------------------
// Inbound listener section (task 4.1, rc-5yon)
// -------------------------------------------------------------------------

#[test]
fn inbound_unknown_field_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
inbound:
  bindVar: INBOUND
  bogus: 1
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::Validation { .. }),
        "expected Validation, got {err}"
    );
    assert!(
        rendered.contains("bogus"),
        "error must name the unknown field `bogus`: {rendered}"
    );
    assert!(
        rendered.contains("inbound"),
        "error must name the `inbound` section: {rendered}"
    );
}

#[cfg(not(feature = "http"))]
#[test]
fn inbound_without_feature_rejected_named() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
inbound:
  bindVar: INBOUND
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::Validation { .. }),
        "expected Validation, got {err}"
    );
    assert!(
        rendered.contains("inbound"),
        "error must name the `inbound` section: {rendered}"
    );
    assert!(
        rendered.contains("http"),
        "error must name the `http` feature gate: {rendered}"
    );
}

/// Reserved-key symmetry (rc-5yon): the inbound listener's bindVar is
/// a harness binding, so a document `env` key of the same name is
/// rejected at load, exactly like an endpoint bindVar collision.
/// Feature-gated: without `http` the declaration itself is rejected
/// first (demand-gated activation), so the collision never surfaces.
#[cfg(feature = "http")]
#[test]
fn inbound_bindvar_env_collision_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
inbound:
  bindVar: INBOUND
env:
  INBOUND: "http://127.0.0.1:18080"
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    match err {
        DocError::ReservedEnvKey { key, endpoint } => {
            assert_eq!(key, "INBOUND", "error must name the reserved key");
            assert_eq!(
                endpoint, "inbound",
                "error must name the reserving `inbound:` section"
            );
        }
        other => panic!("expected ReservedEnvKey, got {other}"),
    }
    assert!(
        rendered.contains("INBOUND"),
        "rendered error must name the reserved key: {rendered}"
    );
    assert!(
        rendered.contains("doc-validation"),
        "rendered error must name the doc-validation class: {rendered}"
    );
}

#[test]
fn inbound_section_optional() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
"#,
    )
    .expect("parse must succeed");
    assert!(doc.inbound.is_none(), "no `inbound:` was declared");
}

#[test]
fn partner_query_subset_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      atLeast: 1
      query: {a: "1+1", b: "2"}
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match action {
        ScenarioAction::Validate { expectation, .. } => {
            assert_eq!(
                expectation,
                &ValidateExpectation::Partner(PartnerExpectation {
                    bound: CountBound::AtLeast(1),
                    method: None,
                    path: None,
                    query: Some(BTreeMap::from([
                        ("a".to_string(), "1+1".to_string()),
                        ("b".to_string(), "2".to_string()),
                    ])),
                    requests: None,
                }),
                "expectation must parse the query subset map"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn partner_requests_parse_into_shapes() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      method: POST
      requests:
      - body:
          jsonSubset:
            k: "1"
      - {}
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match action {
        ScenarioAction::Validate { expectation, .. } => {
            assert_eq!(
                expectation,
                &ValidateExpectation::Partner(PartnerExpectation {
                    bound: CountBound::Exact(2),
                    method: Some("POST".to_string()),
                    path: None,
                    query: None,
                    requests: Some(vec![
                        RequestShape {
                            method: None,
                            path: None,
                            query: None,
                            body: Some(Expectation::JsonSubset(json!({"k": "1"}))),
                        },
                        RequestShape {
                            method: None,
                            path: None,
                            query: None,
                            body: None,
                        },
                    ]),
                }),
                "expectation must parse the per-request shapes and imply the exact count"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn partner_requests_bare_body_is_equals() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      requests:
      - body:
          idempotencyKey: idem-42
          orderId: ord-7
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.get(1).expect("two actions");
    match action {
        ScenarioAction::Validate { expectation, .. } => {
            assert_eq!(
                expectation,
                &ValidateExpectation::Partner(PartnerExpectation {
                    bound: CountBound::Exact(1),
                    method: None,
                    path: None,
                    query: None,
                    requests: Some(vec![RequestShape {
                        method: None,
                        path: None,
                        query: None,
                        body: Some(Expectation::Equals(json!({
                            "idempotencyKey": "idem-42",
                            "orderId": "ord-7",
                        }))),
                    }]),
                }),
                "a multi-key body object must read as a literal equals (dual grammar)"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

#[test]
fn partner_requests_mixed_with_count_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      count: 2
      requests: [{}]
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("requests") && message.contains("count"),
                "message must name both exclusive keys: {message}"
            );
            assert!(
                message.contains("exclusive"),
                "message must name the keys as exclusive: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_requests_empty_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      requests: []
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("atMost: 0"),
                "message must teach the `atMost: 0` absence form: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_requests_unknown_entry_field_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      requests:
      - bodySubset: {}
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("unknown field `bodySubset`"),
                "message must name the unknown entry field: {message}"
            );
            assert!(
                message.contains("`method`") && message.contains("`body`"),
                "message must list the expected entry fields: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_requests_entry_path_exclusivity_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      requests:
      - path: /a
        pathContains: /b
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("path") && message.contains("pathContains"),
                "message must name both path keys: {message}"
            );
            assert!(
                message.contains("exclusive"),
                "message must name the path keys as exclusive: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

#[test]
fn partner_requests_entry_not_a_map_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      requests: ["nope"]
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 1, "error must name the action index");
            assert!(
                message.contains("entry 1"),
                "message must name the offending entry: {message}"
            );
        }
        other => panic!("expected Validation, got {other}"),
    }
}

// -------------------------------------------------------------------------
// The `sql:` action in a build WITHOUT the `sql` feature (bd rc-25lup.1).
//
// Ordering mandate: validation (read/empty-prepare defects) runs BEFORE
// the demand gate, so document defects keep their statement-level
// diagnostics in this configuration too; only a structurally valid
// action reaches the named demand-gate error.
// -------------------------------------------------------------------------

/// A structurally valid `sql:` action is a named demand-gate error: it
/// names the `sql` feature and the rebuild instruction.
#[cfg(not(feature = "sql"))]
#[test]
fn sql_action_without_feature_is_named_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sql:
    datasource: appdb
    prepare:
    - CREATE TABLE t (v TEXT)
"#,
    )
    .expect_err("parse must fail without the sql feature");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "the error must name the action index");
            assert!(
                message.contains("`sql` requires the `sql` feature"),
                "the error must name the demand gate: {message}"
            );
            assert!(
                message.contains("--features sql"),
                "the error must carry the rebuild instruction: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// A read prepare statement fails doc-validation (statement-level),
/// not the demand gate: the document defect precedes activation.
#[cfg(not(feature = "sql"))]
#[test]
fn sql_read_rejected_without_feature() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sql:
    datasource: appdb
    prepare:
    - (SELECT 1)
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "the error must name the action index");
            assert!(
                message.contains("statement 0"),
                "the error must name the statement index: {message}"
            );
            assert!(
                !message.contains("feature"),
                "validation must fire before the demand gate: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// A CTE read is a read too: the same validation-before-demand-gate
/// ordering without the feature.
#[cfg(not(feature = "sql"))]
#[test]
fn sql_with_rejected_without_feature() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sql:
    datasource: appdb
    prepare:
    - with cte as (select 1) select * from cte
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "the error must name the action index");
            assert!(
                message.contains("statement 0"),
                "the error must name the statement index: {message}"
            );
            assert!(
                !message.contains("feature"),
                "validation must fire before the demand gate: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// An empty prepare list names the action index before the demand
/// gate fires.
#[cfg(not(feature = "sql"))]
#[test]
fn sql_empty_prepare_rejected_without_feature() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sql:
    datasource: appdb
    prepare: []
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "the error must name the action index");
            assert!(
                message.contains("prepare list must not be empty"),
                "the error must name the empty prepare list: {message}"
            );
            assert!(
                !message.contains("feature"),
                "validation must fire before the demand gate: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// `ignore` verb (Task 2.1, sql-validate-target): the shared dual grammar
// gains the wildcard verb, mirroring the `exists` no-argument law.
// ---------------------------------------------------------------------------

/// `{ignore: null}` parses to `Expectation::Any`: the wildcard verb,
/// the Citrus `@ignore@` equivalent (shared dual grammar, same verb
/// set as `exists`).
#[test]
fn ignore_verb_parses_to_any() {
    let expectation = expectation_from_value(&json!({ "ignore": null }), 0, "expectation")
        .expect("ignore with a null payload parses");
    assert!(
        matches!(expectation, Expectation::Any),
        "expected Expectation::Any, got {expectation:?}"
    );
}

/// A non-null payload is a grammar error mirroring the `exists` law:
/// the wildcard takes no argument.
#[test]
fn ignore_takes_no_argument() {
    let err = expectation_from_value(&json!({ "ignore": 5 }), 0, "expectation")
        .expect_err("ignore with a payload must fail");
    let display = err.to_string();
    assert!(
        display.contains("`ignore` takes no argument"),
        "error must name the no-argument law: {display}"
    );
}

/// Pins the verb's runtime meaning at the grammar layer: `Any` holds
/// for every value including null.
#[test]
fn ignore_matches_any_cell() {
    for value in [json!(null), json!(3), json!("x")] {
        assert!(
            expectation_matches(&Expectation::Any, &value),
            "Any must match {value:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// `absent` verb and `select` field (Task 1.2, scenario-absent-assertions):
// the shared dual grammar gains the path-scoped absence verb, and the
// `lastReceived` validate target gains the selector the runner projects
// through. Every other grammar position and target rejects an `Absent`
// expectation at load.
// ---------------------------------------------------------------------------

/// Asserts a load error is a `DocError::Validation` naming `index` and
/// carrying `needle` in its message.
fn assert_validation_error(err: &DocError, index: usize, needle: &str) {
    match err {
        DocError::Validation {
            index: actual,
            message,
        } => {
            assert_eq!(
                *actual, index,
                "error must name the action index: {message}"
            );
            assert!(
                message.contains(needle),
                "error must contain `{needle}`: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// `{absent: null}` parses to `Expectation::Absent`: the path-scoped
/// absence verb, mirroring the `exists` no-argument law.
#[test]
fn absent_null_payload_parses_to_absent() {
    let expectation = expectation_from_value(&json!({ "absent": null }), 0, "expectation")
        .expect("absent with a null payload parses");
    assert!(
        matches!(expectation, Expectation::Absent),
        "expected Expectation::Absent, got {expectation:?}"
    );
}

/// A non-null payload is a grammar error mirroring `exists`: the
/// absence verb takes no argument.
#[test]
fn absent_non_null_payload_is_grammar_error() {
    let err = expectation_from_value(&json!({ "absent": "x" }), 0, "expectation")
        .expect_err("absent with a payload must fail");
    assert_validation_error(&err, 0, "`absent` takes no argument");
}

/// A bare `absent` string stays a literal equality: only the object
/// form is the verb.
#[test]
fn bare_absent_string_stays_literal_equals() {
    let expectation = expectation_from_value(&json!("absent"), 0, "expectation")
        .expect("a bare string parses as a literal");
    assert_eq!(expectation, Expectation::Equals(json!("absent")));
}

/// `select` on a non-`lastReceived` target is a load error: only the
/// last received message carries the projectionable source.
#[test]
fn select_on_variable_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      variable: v
    select: headers.X
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "only valid on a `lastReceived`");
}

/// The select-target guard is independent of the absent pre-check: a
/// plain expectation on a non-`lastReceived` target still reports the
/// target restriction, not a matcher pairing error.
#[test]
fn select_on_variable_target_with_plain_expectation_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      variable: v
    select: headers.X
    expectation:
      equals: v
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(
        &err,
        0,
        "`select` is only valid on a `lastReceived` validate target",
    );
}

/// `select` exists solely for absence assertions: pairing it with a
/// materialized matcher is rejected at load.
#[test]
fn select_with_non_absent_expectation_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: headers.X
    expectation:
      equals: v
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "solely for absence");
}

/// An absence assertion without a selector has no subject to prove
/// absent: `select` is mandatory.
#[test]
fn absent_without_select_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "requires `select`");
}

/// `absent` on a variable target is a load error: variables resolve to
/// materialized values, never a none-projection.
#[test]
fn absent_on_variable_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      variable: v
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "only valid on a `lastReceived`");
}

/// `absent` on a partner target is a load error with the same
/// absence-specific diagnostic.
#[test]
fn absent_on_partner_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      partner: "partner://app"
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "only valid on a `lastReceived`");
}

/// `absent` on a sql target is a load error with the same
/// absence-specific diagnostic.
#[test]
fn absent_on_sql_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: ds
        query: SELECT 1
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "only valid on a `lastReceived`");
}

/// `absent` on a surreal target is a load error with the same
/// absence-specific diagnostic.
#[test]
fn absent_on_surreal_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: ds
        query: SELECT * FROM t
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "only valid on a `lastReceived`");
}

/// `absent` on a redis target is a load error with the same
/// absence-specific diagnostic.
#[test]
fn absent_on_redis_target_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      redis:
        datasource: ds
        key: k
        type: string
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "only valid on a `lastReceived`");
}

/// Redis cells delegate to the shared sql row grammar: an `absent` cell
/// is rejected there with the absence-specific diagnostic.
#[test]
fn absent_in_redis_row_cell_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      redis:
        datasource: ds
        key: k
        type: string
    expectation:
      rows: [[{absent: null}]]
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(
        &err,
        0,
        "only valid on a `lastReceived` validate target with `select`",
    );
}

/// An unknown selector head can never prove absence: the projection
/// would always resolve.
#[test]
fn select_unknown_head_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: header.X-Internal
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "cannot prove absence");
    assert_validation_error(&err, 0, "header.X-Internal");
}

/// A bare `body` selector always resolves, so it cannot prove absence.
#[test]
fn select_bare_head_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: body
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "cannot prove absence");
    assert_validation_error(&err, 0, "`body`");
}

/// A scalar head (`status`) always resolves (absent scalars map to
/// null), so it cannot prove absence.
#[test]
fn select_scalar_head_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: status
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "cannot prove absence");
    assert_validation_error(&err, 0, "`status`");
}

/// A scalar sub-path (`status.why`) fails the head match like its bare
/// scalar twin.
#[test]
fn select_scalar_subpath_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: status.why
    expectation:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(&err, 0, "cannot prove absence");
    assert_validation_error(&err, 0, "status.why");
}

/// A recognized head with an empty sub-path always resolves to the
/// whole header set or body, so it cannot prove absence either.
#[test]
fn select_empty_subpath_is_load_error() {
    for selector in ["body.", "headers."] {
        let err = parse_case(&format!(
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: {selector}
    expectation:
      absent: null
"#
        ))
        .expect_err("parse must fail");
        assert_validation_error(&err, 0, "cannot prove absence");
        assert_validation_error(&err, 0, &format!("`{selector}`"));
    }
}

/// `send.expectReply` reuses the dual grammar but has no `select`
/// projection: an `absent` reply expectation is rejected at load.
#[test]
fn absent_in_expect_reply_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to: direct:start
    expectReply:
      absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(
        &err,
        0,
        "only valid on a `lastReceived` validate target with `select`",
    );
}

/// A partner `requests` entry body reuses the dual grammar but has no
/// `select` projection: an `absent` body expectation is rejected.
#[test]
fn absent_in_partner_request_body_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:0/order
      provisioning: harness
- validate:
    target:
      partner: http://127.0.0.1:0/order
    expectation:
      requests:
      - body:
          absent: null
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(
        &err,
        1,
        "only valid on a `lastReceived` validate target with `select`",
    );
}

/// A sql row cell reuses the dual grammar but has no `select`
/// projection: an `absent` cell is rejected at load.
#[test]
fn absent_in_row_cell_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: ds
        query: SELECT 1
    expectation:
      columns: [c]
      rows: [[{absent: null}]]
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(
        &err,
        0,
        "only valid on a `lastReceived` validate target with `select`",
    );
}

/// The surreal target delegates its cell grammar to the shared sql row
/// parser, so an `absent` cell is rejected there with the same
/// absence-specific diagnostic.
#[test]
fn absent_in_surreal_row_cell_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: ds
        query: SELECT * FROM t
    expectation:
      columns: [c]
      rows: [[{absent: null}]]
"#,
    )
    .expect_err("parse must fail");
    assert_validation_error(
        &err,
        0,
        "only valid on a `lastReceived` validate target with `select`",
    );
}

/// The valid grammar carries the selector onto the parsed action and
/// pairs it with the `Absent` matcher.
#[test]
fn select_with_valid_grammar_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: "partner://app"
    select: headers.X-Internal-Token
    expectation:
      absent: null
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate {
            select,
            expectation,
            ..
        } => {
            assert_eq!(
                select.as_deref(),
                Some("headers.X-Internal-Token"),
                "the parsed action must carry the selector"
            );
            assert_eq!(
                expectation,
                &ValidateExpectation::Message(Expectation::Absent),
                "the expectation must parse as the absence matcher"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

/// The crate README and the book's "Asserting absence" section are the
/// grammar's documentation. This test parses the guide's worked example
/// VERBATIM, so a drift between the guide and the grammar fails here.
/// When the guide example changes, copy it here and keep the two in
/// step.
#[test]
fn guide_worked_example_parses() {
    let doc = parse_case(
        r#"
routeFiles:
  - routes/bridge.yaml
scenario:
  - send:
      to: direct:start
      body: order-7f3a
  - receive:
      from:
        endpoint: http://127.0.0.1:0/upstream
        provisioning: harness
        bindVar: UPSTREAM
      deadline: 5s
      extract:
        correlation: headers.X-Correlation-Id
  - validate:
      target:
        lastReceived: http://127.0.0.1:0/upstream
      select: headers.X-Internal-Token
      expectation:
        absent: null
  - validate:
      target:
        variable: correlation
      expectation:
        exists: null
"#,
    )
    .expect("the guide's worked example must load");

    let (select, expectation) = doc
        .scenario
        .iter()
        .find_map(|action| match action {
            ScenarioAction::Validate {
                select: Some(select),
                expectation,
                ..
            } if select == "headers.X-Internal-Token" => Some((select, expectation)),
            _ => None,
        })
        .expect("the example carries the absence validate");
    assert_eq!(select, "headers.X-Internal-Token");
    assert_eq!(
        expectation,
        &ValidateExpectation::Message(Expectation::Absent),
        "the example must parse as the absence matcher"
    );
}

// ---------------------------------------------------------------------------
// sql validate target (Task 2.2, sql-validate-target): the `sql` key,
// the sql expectation grammar, and the ORDER-BY nondeterminism advisory.
// ---------------------------------------------------------------------------

/// A validate action whose `sql` target parses keeps the datasource
/// name and the doc-authored read query, and pairs the target with the
/// row-shape grammar (`ValidateExpectation::Rows`).
#[test]
fn sql_target_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: SELECT id FROM t ORDER BY id
    expectation:
      rows: [[1]]
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Validate {
            target,
            expectation,
            ..
        } => {
            match target {
                ScenarioTarget::Sql(target) => {
                    assert_eq!(
                        target.datasource, "appdb",
                        "target must keep the datasource identifier"
                    );
                    assert_eq!(
                        target.query, "SELECT id FROM t ORDER BY id",
                        "target must keep the doc-authored read query"
                    );
                }
                other => panic!("expected Sql, got {other:?}"),
            }
            assert_eq!(
                expectation,
                &ValidateExpectation::Rows(RowsExpectation {
                    columns: None,
                    unordered: false,
                    rows: Some(vec![vec![Expectation::Equals(json!(1))]]),
                    bound: None,
                }),
                "expectation must parse as the sql row shape"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

/// A mutation query is a doc-validation error naming the action index
/// and the read rule: the validate sql target owns reads, the `sql:`
/// prepare action owns mutations.
#[test]
fn mutation_query_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: INSERT INTO t VALUES (1)
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("reads belong to the validate sql target"),
                "error must state the read rule: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// A CTE read parses: the same prefix law the prepare-side lint uses.
/// The expectation stays a count bound so this test emits no ORDER-BY
/// advisory (the advisory owns its own windowed tests).
#[test]
fn with_prefix_query_accepts() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: with c as (select 1) select * from c
    expectation:
      count: 1
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate {
            target: ScenarioTarget::Sql(target),
            ..
        } => {
            assert_eq!(
                target.query, "with c as (select 1) select * from c",
                "the CTE read must parse verbatim"
            );
        }
        other => panic!("expected Validate with Sql target, got {other:?}"),
    }
}

/// A parenthesis-wrapped read parses: `is_read_statement` re-trims
/// after each dropped `(` (expectation stays a count bound — no
/// advisory).
#[test]
fn paren_wrapped_select_accepts() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: (select 1)
    expectation:
      count: 1
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate {
            target: ScenarioTarget::Sql(target),
            ..
        } => {
            assert_eq!(target.query, "(select 1)", "the wrapped read must parse");
        }
        other => panic!("expected Validate with Sql target, got {other:?}"),
    }
}

/// An unknown field inside the `sql` payload is rejected by serde's
/// deny-unknown rule, naming the offending key.
#[test]
fn sql_target_unknown_field_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: select 1
        extra: true
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("unknown field") && message.contains("extra"),
                "serde deny-unknown error must name `extra`: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// Empty `datasource` and empty `query` are each doc-validation
/// errors: an identifier law with an empty name asserts nothing.
#[test]
fn empty_datasource_or_query_rejected() {
    let cases = [
        (
            "datasource",
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: ""
        query: "select 1"
    expectation:
      count: 1
"#,
        ),
        (
            "query",
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: "appdb"
        query: ""
    expectation:
      count: 1
"#,
        ),
    ];
    for (field, text) in cases {
        let err = parse_case(text).expect_err("parse must fail");
        match err {
            DocError::Validation { index, message } => {
                assert_eq!(index, 0, "error must name the action index");
                assert!(
                    message.contains(&format!("non-empty `{field}`")),
                    "error must name the empty `{field}`: {message}"
                );
            }
            other => panic!("expected Validation, got {other:?}"),
        }
    }
}

/// The poll deadline is valid on a sql target: the read runs against a
/// live datasource and may be worth bounding.
#[test]
fn deadline_on_sql_target_accepts() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: select 1
    expectation:
      count: 1
    deadline: 2s
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate { deadline, .. } => {
            assert_eq!(
                *deadline,
                Some(Duration::from_secs(2)),
                "deadline must parse as a humantime duration"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

/// Existing behavior stands: `deadline` on a `lastReceived` target is
/// still rejected, and the error now names all three valid targets.
#[test]
fn deadline_on_last_received_still_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      lastReceived: http://127.0.0.1:9999/hook
    expectation:
      equals: ok
    deadline: 5s
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("`partner`, `sql`, or `surreal`"),
                "message must name all three valid targets: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// `elapsedAtLeast` stays `lastReceived`-only: a sql read carries no
/// wire arrival to measure.
#[test]
fn elapsed_at_least_on_sql_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: select 1
    expectation:
      count: 1
    elapsedAtLeast: 1s
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("elapsedAtLeast"),
                "message must name `elapsedAtLeast`: {message}"
            );
            assert!(
                message.contains("lastReceived"),
                "message must name the only valid target kind: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// Pins the ORDER-BY predicate: case-insensitive, `\s+` between the
/// words (newlines included), and the documented string-literal false
/// positive stays true (advisory-only).
#[test]
fn order_by_predicate() {
    assert!(sql_query_lacks_order_by("SELECT * FROM t"));
    assert!(!sql_query_lacks_order_by("select * from t order by id"));
    assert!(
        !sql_query_lacks_order_by("SELECT * FROM t ORDER\nBY id"),
        "`\\s+` must cover the newline between the words"
    );
    assert!(
        sql_query_lacks_order_by("select 'totally ordered by intent' from t"),
        "documented false positive: a string literal trips the token search"
    );
}

/// The `unordered` flag carries through to `RowsExpectation.unordered`.
#[test]
fn unordered_flag_parses() {
    let rows = sql_expectation_from_value(&json!({ "unordered": true, "rows": [[1]] }), 0)
        .expect("unordered flag parses");
    assert!(rows.unordered, "unordered must carry through");
    assert!(rows.rows.is_some(), "the rows shape stays populated");
    assert_eq!(rows.bound, None, "the bound stays unset in the rows shape");
}

/// Row cells parse through the shared matcher grammar: literals, verb
/// maps, and the `ignore`/`equals` null verbs alike.
#[test]
fn sql_expectation_rows_cells() {
    let rows = sql_expectation_from_value(
        &json!({
            "rows": [
                [1, "a"],
                [2, {"contains": "b"}],
                [{"ignore": null}, {"equals": null}]
            ],
            "columns": ["id", "name"]
        }),
        0,
    )
    .expect("rows shape parses");
    assert_eq!(
        rows.rows.as_ref().map(Vec::len),
        Some(3),
        "three row patterns must parse: {:?}",
        rows.rows
    );
    assert_eq!(
        rows.columns,
        Some(vec!["id".to_string(), "name".to_string()]),
        "the column projection must carry the declared names"
    );
    assert_eq!(rows.bound, None, "the rows shape leaves the bound unset");
    let parsed = rows.rows.expect("rows populated");
    assert_eq!(
        parsed[1][1],
        Expectation::Contains("b".to_string()),
        "verb-map cells parse through the matcher grammar"
    );
    assert_eq!(
        parsed[2][0],
        Expectation::Any,
        "the ignore verb parses to the wildcard"
    );
}

/// The four count-key forms parse to their `CountBound` shapes with
/// the partner semantics.
#[test]
fn sql_expectation_count_bound_forms() {
    let bound = |value: serde_json::Value| {
        sql_expectation_from_value(&value, 0)
            .expect("count shape parses")
            .bound
    };
    assert_eq!(bound(json!({ "count": 3 })), Some(CountBound::Exact(3)));
    assert_eq!(bound(json!({ "atLeast": 2 })), Some(CountBound::AtLeast(2)));
    assert_eq!(bound(json!({ "atMost": 5 })), Some(CountBound::AtMost(5)));
    assert_eq!(
        bound(json!({ "atLeast": 1, "atMost": 3 })),
        Some(CountBound::Range(1, 3))
    );
}

/// `rows` and any count key are exclusive: the error names both keys.
#[test]
fn sql_expectation_rows_and_bound_exclusive() {
    let err = sql_expectation_from_value(&json!({ "rows": [[1]], "count": 1 }), 0)
        .expect_err("rows and a bound cannot coexist");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("`rows`") && message.contains("`count`"),
                "error must name both keys: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// An empty `rows` list asserts nothing and is rejected.
#[test]
fn sql_expectation_empty_rows_rejected() {
    let err =
        sql_expectation_from_value(&json!({ "rows": [] }), 0).expect_err("empty rows must fail");
    let display = err.to_string();
    assert!(
        display.contains("`rows` must not be empty"),
        "error must name the empty rows list: {display}"
    );
}

/// A row whose width differs from the declared `columns` fails naming
/// the action index AND the row index.
#[test]
fn sql_expectation_row_length_names_row_index() {
    let err = sql_expectation_from_value(
        &json!({ "columns": ["id", "name"], "rows": [[1, "a"], [1, "a", "extra"]] }),
        0,
    )
    .expect_err("width mismatch must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("row 1"),
                "error must name the offending row index: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// An unknown sql-expectation field fails listing the recognized keys.
#[test]
fn sql_expectation_unknown_field_rejected() {
    let err = sql_expectation_from_value(&json!({ "rows": [[1]], "foo": 1 }), 0)
        .expect_err("unknown field must fail");
    let display = err.to_string();
    assert!(
        display.contains("unknown field `foo`"),
        "error must name the unknown field: {display}"
    );
    for key in ["rows", "columns", "unordered", "count", "atLeast", "atMost"] {
        assert!(
            display.contains(&format!("`{key}`")),
            "error must list the recognized key `{key}`: {display}"
        );
    }
}

/// `columns` must be a non-empty list of strings.
#[test]
fn sql_expectation_columns_must_be_nonempty_strings() {
    let cases = [
        json!({ "columns": [], "rows": [[1]] }),
        json!({ "columns": [1], "rows": [[1]] }),
    ];
    for case in cases {
        let err =
            sql_expectation_from_value(&case, 0).expect_err("columns must be non-empty strings");
        let display = err.to_string();
        assert!(
            display.contains("`columns`"),
            "error must name `columns`: {display}"
        );
    }
}

/// Duplicate column names are rejected naming the duplicated column.
#[test]
fn sql_expectation_columns_duplicate_rejected() {
    let err = sql_expectation_from_value(&json!({ "columns": ["id", "id"], "rows": [[1, 2]] }), 0)
        .expect_err("duplicate columns must fail");
    let display = err.to_string();
    assert!(
        display.contains("duplicate column name `id`"),
        "error must name the duplicated column: {display}"
    );
}

/// Serializes the two advisory tests' window sections: a window is
/// open to every event in its interval, so a parallel sibling's
/// advisory would land in the window under count.
static ADVISORY_LOCK: Mutex<()> = Mutex::new(());

/// Install a bare registry as the process-global tracing default, once
/// per test binary. Guards the advisory capture tests below against
/// callsite-interest poisoning: `tracing` caches each callsite's
/// `Interest` process-wide from its FIRST macro execution, evaluated
/// against the executing thread's dispatcher. Subscriber-less sibling
/// tests in this binary parse validate documents with ordered `rows`
/// over `ORDER BY`-less queries and hit the shared advisory warn!
/// callsite (`document.rs`, "sql query has no `ORDER BY`") first,
/// caching `Interest::never` — the scoped `with_default` capture then
/// silently drops the advisory. The global registry heals prior poison
/// and floors future rebuilds at `sometimes` (fix pattern: c3853198;
/// bd rc-img5).
fn ensure_global_tracing_default() {
    static INIT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if INIT.set(()).is_ok() {
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry());
    }
}

/// An ordered `rows` assertion over a query without `ORDER BY` emits
/// exactly one advisory warn naming the action index and the
/// nondeterminism.
///
/// The parse runs under a scoped capture dispatch: the process-global
/// subscriber seat is first-wins, and another module's test (a boot
/// path) may own it by the time this runs — the scoped dispatch makes
/// the capture deterministic whatever the seat's state.
#[test]
fn ordered_without_order_by_warns_once() {
    let _guard = ADVISORY_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    ensure_global_tracing_default();
    let dispatch = crate::log_capture::scoped_capture_dispatch();
    let window = crate::log_capture::open_window();
    let _doc = tracing::dispatcher::with_default(&dispatch, || {
        parse_case(
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: SELECT id FROM t
    expectation:
      rows: [[1]]
"#,
        )
        .expect("parse must succeed")
    });
    let events = window.close();
    let advisories: Vec<_> = events
        .iter()
        .filter(|event| event.level == tracing::Level::WARN && event.message.contains("ORDER BY"))
        .collect();
    assert_eq!(
        advisories.len(),
        1,
        "exactly one advisory warn must fire: {events:?}"
    );
    assert!(
        advisories[0].message.contains("action 0"),
        "the advisory names the action index: {}",
        advisories[0].message
    );
    assert!(
        advisories[0].message.contains("nondeterministic"),
        "the advisory states the nondeterminism: {}",
        advisories[0].message
    );
}

/// An `unordered` shape never advises: the flag is the documented fix.
/// Same scoped-dispatch capture as the ordered twin.
#[test]
fn unordered_without_order_by_does_not_warn() {
    let _guard = ADVISORY_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    ensure_global_tracing_default();
    let dispatch = crate::log_capture::scoped_capture_dispatch();
    let window = crate::log_capture::open_window();
    let _doc = tracing::dispatcher::with_default(&dispatch, || {
        parse_case(
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      sql:
        datasource: appdb
        query: SELECT id FROM t
    expectation:
      unordered: true
      rows: [[1]]
"#,
        )
        .expect("parse must succeed")
    });
    let events = window.close();
    assert!(
        !events
            .iter()
            .any(|event| event.level == tracing::Level::WARN && event.message.contains("ORDER BY")),
        "an unordered shape never advises: {events:?}"
    );
}

// ---------------------------------------------------------------------------
// surreal validate target (Task 1.2, surreal-state-tier): the `surreal`
// key reuses the sql row grammar (no new expectation type), with the
// read gate, the single-statement law, the rows-requires-columns
// deviation, and deadline validity. Load-level: identical in both
// feature configurations.
// ---------------------------------------------------------------------------

/// A validate action whose `surreal` target parses keeps the datasource
/// name and the doc-authored read query, pairing the target with the
/// row-shape grammar (`ValidateExpectation::Rows`). The query carries
/// `ORDER BY` so the advisory owns its own windowed tests.
#[test]
fn surreal_target_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user ORDER BY id
    expectation:
      columns: [id, name]
      rows: [[1, "a"]]
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Validate {
            target,
            expectation,
            ..
        } => {
            match target {
                ScenarioTarget::Surreal(target) => {
                    assert_eq!(
                        target.datasource, "statedb",
                        "target must keep the datasource identifier"
                    );
                    assert_eq!(
                        target.query, "SELECT * FROM user ORDER BY id",
                        "target must keep the doc-authored read query"
                    );
                }
                other => panic!("expected Surreal, got {other:?}"),
            }
            assert!(
                matches!(expectation, ValidateExpectation::Rows(_)),
                "expectation must parse as the row shape: {expectation:?}"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

/// A mutation query is a doc-validation error naming the action index
/// and the read rule: the validate surreal target owns reads, the
/// `surreal:` prepare action owns mutations.
#[test]
fn surreal_mutation_query_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: DELETE user
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("reads belong to the validate surreal target"),
                "error must state the read rule: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// A `CREATE` mutation is rejected by the same read gate.
#[test]
fn surreal_create_query_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: CREATE user SET name = 'x'
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("reads belong to the validate surreal target"),
                "error must state the read rule: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// The single-statement law: a `;` separator followed by further
/// non-whitespace text appends a statement, and appended statements
/// are rejected naming the action index.
#[test]
fn surreal_appended_statement_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user; CREATE x SET y = 1
    expectation:
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("single statement"),
                "error must state the single-statement law: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// Surreal-specific deviation (task 1.2): `rows` without `columns` is
/// a doc-validation error naming the action index — the driver returns
/// key-sorted objects, so the projection order is not recoverable.
#[test]
fn surreal_rows_without_columns_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      rows: [[1, "a"]]
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("`rows` requires `columns`"),
                "error must state the rows-requires-columns law: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// Count bounds do NOT require `columns`: an `atLeast` bound asserts
/// the returned row count, which needs no projection order.
#[test]
fn surreal_count_bound_without_columns_loads() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      atLeast: 1
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate {
            expectation: ValidateExpectation::Rows(rows),
            ..
        } => {
            assert_eq!(rows.columns, None, "no columns are declared");
            assert_eq!(rows.bound, Some(CountBound::AtLeast(1)));
            assert!(rows.rows.is_none(), "no row patterns are declared");
        }
        other => panic!("expected Validate with Rows expectation, got {other:?}"),
    }
}

/// `rows` mixed with a count bound stays exclusive through the shared
/// grammar: the error names the expectation node and the action index.
#[test]
fn surreal_rows_mixed_with_count_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      columns: [id]
      rows: [[1]]
      count: 1
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("`rows`") && message.contains("`count`"),
                "error must name the expectation node and both keys: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// A row tuple whose width differs from the declared `columns` fails
/// naming the action index AND the offending row index, through the
/// shared grammar.
#[test]
fn surreal_row_length_mismatch_is_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      columns: [id, name]
      rows: [[1, "a", "extra"]]
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("row 0"),
                "error must name the offending row index: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// The poll deadline is valid on a surreal target: the read runs
/// against a live datasource and may be worth bounding.
#[test]
fn surreal_deadline_accepted() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      count: 1
    deadline: 2s
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate { deadline, .. } => {
            assert_eq!(
                *deadline,
                Some(Duration::from_secs(2)),
                "deadline must parse as a humantime duration"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

/// An ordered `rows` assertion (columns declared) over a surreal query
/// without `ORDER BY` emits exactly one advisory warn naming the
/// action index — the sql loader rule applied to the surreal target.
/// Same scoped-dispatch capture as the sql twin.
#[test]
fn surreal_ordered_rows_without_order_by_warns_once() {
    let _guard = ADVISORY_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    ensure_global_tracing_default();
    let dispatch = crate::log_capture::scoped_capture_dispatch();
    let window = crate::log_capture::open_window();
    let _doc = tracing::dispatcher::with_default(&dispatch, || {
        parse_case(
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      columns: [id, name]
      rows: [[1, "a"]]
"#,
        )
        .expect("parse must succeed")
    });
    let events = window.close();
    let advisories: Vec<_> = events
        .iter()
        .filter(|event| event.level == tracing::Level::WARN && event.message.contains("ORDER BY"))
        .collect();
    assert_eq!(
        advisories.len(),
        1,
        "exactly one advisory warn must fire: {events:?}"
    );
    assert!(
        advisories[0].message.contains("action 0"),
        "the advisory names the action index: {}",
        advisories[0].message
    );
    assert!(
        advisories[0].message.contains("nondeterministic"),
        "the advisory states the nondeterminism: {}",
        advisories[0].message
    );
}

/// An `unordered` shape never advises on the surreal target either:
/// the flag is the documented fix. Same scoped-dispatch capture.
#[test]
fn surreal_unordered_rows_without_order_by_no_warn() {
    let _guard = ADVISORY_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    ensure_global_tracing_default();
    let dispatch = crate::log_capture::scoped_capture_dispatch();
    let window = crate::log_capture::open_window();
    let _doc = tracing::dispatcher::with_default(&dispatch, || {
        parse_case(
            r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      surreal:
        datasource: statedb
        query: SELECT * FROM user
    expectation:
      unordered: true
      columns: [id, name]
      rows: [[1, "a"]]
"#,
        )
        .expect("parse must succeed")
    });
    let events = window.close();
    assert!(
        !events
            .iter()
            .any(|event| event.level == tracing::Level::WARN && event.message.contains("ORDER BY")),
        "an unordered shape never advises: {events:?}"
    );
}

// ---------------------------------------------------------------------------
// redis validate target (redis-state-tier task 1): the `redis` key, the
// inherent type schema, and the poll deadline.
// ---------------------------------------------------------------------------

/// A validate action whose `redis` target parses keeps the datasource
/// name, the document-authored key, and the declared type, and pairs
/// the target with the reused row-shape grammar
/// (`ValidateExpectation::Rows`).
#[test]
fn redis_target_parses() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      redis:
        datasource: statedb
        key: "user:1"
        type: hash
    expectation:
      count: 1
"#,
    )
    .expect("parse must succeed");
    let action = doc.scenario.first().expect("one action");
    match action {
        ScenarioAction::Validate { target, .. } => {
            assert_eq!(
                target,
                &ScenarioTarget::Redis(RedisTarget {
                    datasource: "statedb".to_string(),
                    key: "user:1".to_string(),
                    r#type: RedisType::Hash,
                    ttl: None,
                }),
                "target must parse into the redis target shape"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

/// The redis target reuses the sql expectation grammar: an expectation
/// that declares neither `rows` nor a count bound fails the reused
/// loader naming the action index.
#[test]
fn redis_target_requires_the_reused_rows_grammar() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      redis:
        datasource: statedb
        key: "k"
        type: string
    expectation: {}
"#,
    )
    .expect_err("parse must fail");
    match err {
        DocError::Validation { index, message } => {
            assert_eq!(index, 0, "error must name the action index");
            assert!(
                message.contains("requires either `rows` or a count bound"),
                "error must be the reused rows grammar error: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
}

/// The poll deadline is valid on a redis target: the read runs against
/// a live datasource and may be worth bounding.
#[test]
fn redis_deadline_accepted() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- validate:
    target:
      redis:
        datasource: statedb
        key: "k"
        type: string
    expectation:
      count: 1
    deadline: 2s
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::Validate { deadline, .. } => {
            assert_eq!(
                *deadline,
                Some(Duration::from_secs(2)),
                "deadline must parse as a humantime duration"
            );
        }
        other => panic!("expected Validate, got {other:?}"),
    }
}

// -------------------------------------------------------------------------
// Document-level `finally:` teardown list (scenario-finally-hooks task
// 1.2). The grammar lands here; execution is task 1.4 and the
// `redis-del` action is task 1.3. Errors name the `finally[i]`
// position through `DocError::FinallyValidation`, never the scenario
// action index the `Validation` variant hardcodes.
// -------------------------------------------------------------------------

#[test]
fn finally_key_parses_sleep_only() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally:
- sleep:
    duration: 2ms
"#,
    )
    .expect("parse must succeed");
    let finally = doc.finally.expect("declared finally list must parse");
    assert_eq!(finally.len(), 1, "one declared entry");
    match finally.first().expect("one entry") {
        ScenarioAction::Sleep { duration } => {
            assert_eq!(*duration, Duration::from_millis(2));
        }
        other => panic!("expected Sleep, got {other:?}"),
    }
}

#[test]
fn finally_rejects_a_verdict_action_at_load() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally:
- send:
    to: "direct:x"
    body: "y"
"#,
    )
    .expect_err("parse must fail");
    match &err {
        DocError::FinallyValidation { index, message } => {
            assert_eq!(*index, 0, "error must name the finally position");
            assert!(
                message.contains("send"),
                "message must name the rejected action key: {message}"
            );
        }
        other => panic!("expected FinallyValidation, got {other:?}"),
    }
    let rendered = err.to_string();
    assert!(
        rendered.contains("send"),
        "rendered error must name the action key: {rendered}"
    );
    assert!(
        rendered.contains("finally[0]"),
        "rendered error must name the finally position: {rendered}"
    );
}

#[test]
fn declared_but_empty_finally_list_is_a_load_error() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally: []
"#,
    )
    .expect_err("parse must fail");
    assert!(
        matches!(err, DocError::FinallyValidation { .. }),
        "expected FinallyValidation, got {err:?}"
    );
    assert!(
        err.to_string().contains("finally"),
        "rendered error must name `finally`: {err}"
    );
}

#[test]
fn finally_is_optional() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
"#,
    )
    .expect("parse must succeed");
    assert!(
        doc.finally.is_none(),
        "a document without `finally:` must parse with no teardown list"
    );
}

/// A `finally:` entry runs through the same converter as a scenario
/// action, so the sql grammar (read rejection) fires before the
/// feature demand gate and is re-positioned at `finally[0]`.
#[cfg(not(feature = "sql"))]
#[test]
fn finally_grammar_validation_precedes_the_demand_gate() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally:
- sql:
    datasource: db
    prepare:
    - SELECT 1
"#,
    )
    .expect_err("parse must fail");
    match &err {
        DocError::FinallyValidation { index, message } => {
            assert_eq!(*index, 0, "error must name the finally position");
            assert!(
                message.contains("read"),
                "message must be the read-statement grammar error: {message}"
            );
            assert!(
                !message.contains("requires the `sql` feature"),
                "grammar must precede the demand gate: {message}"
            );
        }
        other => panic!("expected FinallyValidation, got {other:?}"),
    }
    assert!(
        err.to_string().contains("finally[0]"),
        "rendered error must name the finally position: {err}"
    );
}

// -------------------------------------------------------------------------
// Scenario `redis:` delete-only prepare action (scenario-finally-hooks
// task 1.3, bd rc-6wodc). The grammar is ungated and runs in every
// build; only execution is demand-gated behind the `redis` feature.
// -------------------------------------------------------------------------

/// The `del` list takes literal keys only: a glob metacharacter is a
/// load-time grammar defect in BOTH feature configurations (grammar
/// precedes the demand gate), naming the key and the characters found.
#[test]
fn redis_del_rejects_a_pattern_key() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- redis:
    datasource: cache
    del:
    - "orders:*"
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    assert!(
        rendered.contains("orders:*"),
        "rendered error must name the key: {rendered}"
    );
    assert!(
        rendered.contains("`*`"),
        "rendered error must name the metacharacter: {rendered}"
    );
    assert!(
        rendered.contains("literal keys"),
        "rendered error must state the literal-key law: {rendered}"
    );
}

/// An empty `del` list is a load-time grammar defect in both feature
/// configurations, naming `del` and the empty-list defect.
#[test]
fn redis_del_rejects_an_empty_del_list() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- redis:
    datasource: cache
    del: []
"#,
    )
    .expect_err("parse must fail");
    let rendered = err.to_string();
    assert!(
        rendered.contains("`del`"),
        "rendered error must name the field: {rendered}"
    );
    assert!(
        rendered.contains("at least one key"),
        "rendered error must name the empty-list defect: {rendered}"
    );
}

/// A structurally valid redis delete entry reaches the demand gate in
/// a featureless build, which names the feature and the rebuild
/// instruction.
#[cfg(not(feature = "redis"))]
#[test]
fn redis_del_valid_entry_fails_at_the_demand_gate() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- redis:
    datasource: cache
    del:
    - k1
"#,
    )
    .expect_err("parse must fail without the redis feature");
    let rendered = err.to_string();
    assert!(
        rendered.contains("requires the `redis` feature"),
        "rendered error must carry the demand-gate text: {rendered}"
    );
}

/// A `finally:` list accepts the redis delete action alongside sleep:
/// only execution is gated, so a redis-enabled build loads the list.
#[cfg(feature = "redis")]
#[test]
fn finally_key_parses_and_accepts_prepare_actions() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally:
- redis:
    datasource: cache
    del:
    - k1
- sleep:
    duration: 1ms
"#,
    )
    .expect("parse must succeed");
    let finally = doc.finally.expect("declared finally list must parse");
    assert_eq!(finally.len(), 2, "two declared entries");
    match finally.first().expect("first entry") {
        ScenarioAction::RedisDel { datasource, keys } => {
            assert_eq!(datasource, "cache");
            assert_eq!(keys, &vec!["k1".to_string()]);
        }
        other => panic!("expected RedisDel, got {other:?}"),
    }
    assert!(
        matches!(finally.get(1), Some(ScenarioAction::Sleep { .. })),
        "second entry must be Sleep: {finally:?}"
    );
}

/// The redis delete action is also a scenario-list action: the same
/// prepare vocabulary serves seeding and teardown.
#[cfg(feature = "redis")]
#[test]
fn scenario_list_accepts_redis_del() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- redis:
    datasource: cache
    del:
    - k1
    - k2
"#,
    )
    .expect("parse must succeed");
    match doc.scenario.first().expect("one action") {
        ScenarioAction::RedisDel { datasource, keys } => {
            assert_eq!(datasource, "cache");
            assert_eq!(keys, &vec!["k1".to_string(), "k2".to_string()]);
        }
        other => panic!("expected RedisDel, got {other:?}"),
    }
}

/// A structurally valid sql entry reaches the demand gate in a
/// featureless build; the gate text is re-positioned at `finally[0]`.
#[cfg(not(feature = "sql"))]
#[test]
fn finally_sql_valid_entry_fails_at_the_demand_gate() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally:
- sql:
    datasource: db
    prepare:
    - DELETE FROM t
"#,
    )
    .expect_err("parse must fail without the sql feature");
    match &err {
        DocError::FinallyValidation { index, message } => {
            assert_eq!(*index, 0, "error must name the finally position");
            assert!(
                message.contains("requires the `sql` feature"),
                "message must carry the demand-gate text: {message}"
            );
        }
        other => panic!("expected FinallyValidation, got {other:?}"),
    }
    assert!(
        err.to_string().contains("finally[0]"),
        "rendered error must name the finally position: {err}"
    );
}

/// A structurally valid redis delete entry reaches the demand gate in
/// a featureless build; the gate text is re-positioned at `finally[0]`
/// (the `sql` twin).
#[cfg(not(feature = "redis"))]
#[test]
fn finally_redis_del_valid_entry_fails_at_the_demand_gate() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- sleep:
    duration: 1ms
finally:
- redis:
    datasource: cache
    del:
    - k1
"#,
    )
    .expect_err("parse must fail without the redis feature");
    match &err {
        DocError::FinallyValidation { index, message } => {
            assert_eq!(*index, 0, "error must name the finally position");
            assert!(
                message.contains("requires the `redis` feature"),
                "message must carry the demand-gate text: {message}"
            );
        }
        other => panic!("expected FinallyValidation, got {other:?}"),
    }
    assert!(
        err.to_string().contains("finally[0]"),
        "rendered error must name the finally position: {err}"
    );
}

// -------------------------------------------------------------------------
// Document namespaces (bd rc-ql8eq, task 3.1)
// -------------------------------------------------------------------------

/// Namespace bindVar and base are unique within a document; both
/// duplicate forms fail at load naming the offending field.
#[test]
fn namespace_rejects_duplicate_bindvar_or_base() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: a
- bindVar: ns
  base: b
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("duplicate bindVar must fail at load");
    let rendered = err.to_string();
    assert!(
        rendered.contains("doc-validation: namespaces[1]:"),
        "duplicate bindVar must render at the second entry position: {rendered}"
    );
    assert!(
        !rendered.contains("scenario["),
        "document-level namespaces error must not render under scenario[: {rendered}"
    );
    assert!(
        rendered.contains("doc-validation"),
        "error must name the doc-validation class: {rendered}"
    );
    assert!(
        rendered.contains("duplicate bindVar"),
        "error must name the duplicate field: {rendered}"
    );
    assert!(
        rendered.contains("ns"),
        "error must name the colliding bindVar: {rendered}"
    );

    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: first
  base: same
- bindVar: second
  base: same
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("duplicate base must fail at load");
    let rendered = err.to_string();
    assert!(
        rendered.contains("doc-validation: namespaces[1]:"),
        "duplicate base must render at the second entry position: {rendered}"
    );
    assert!(
        !rendered.contains("scenario["),
        "document-level namespaces error must not render under scenario[: {rendered}"
    );
    assert!(
        rendered.contains("doc-validation"),
        "error must name the doc-validation class: {rendered}"
    );
    assert!(
        rendered.contains("duplicate base"),
        "error must name the duplicate field: {rendered}"
    );
    assert!(
        rendered.contains("same"),
        "error must name the colliding base: {rendered}"
    );
}

/// A namespace bindVar is reserved against the document `env:` keys,
/// the `envPassthrough` names, and the partner bindVars; the reverse
/// direction (partner bindVar shadows a declared namespace) fails too.
#[test]
fn namespace_rejects_env_collision() {
    // (a) namespace bindVar equals an `env:` key.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
env:
  ns: fixture
namespaces:
- bindVar: ns
  base: a
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("namespace bindVar must not shadow an env key");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::NamespacesValidation { index: 0, .. }),
        "document namespaces errors must use NamespacesValidation at index 0: {err}"
    );
    assert!(
        rendered.contains("doc-validation: namespaces[0]:"),
        "rendered error must name the namespaces position: {rendered}"
    );
    assert!(
        rendered.contains("ns"),
        "error must name the colliding key: {rendered}"
    );
    assert!(
        rendered.contains("env key"),
        "error must name the reserved env key: {rendered}"
    );
    assert!(
        !rendered.contains("scenario["),
        "document-level namespaces error must not render under scenario[: {rendered}"
    );

    // (b) namespace bindVar equals an `envPassthrough` name.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
envPassthrough: [ns]
namespaces:
- bindVar: ns
  base: a
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("namespace bindVar must not shadow an envPassthrough name");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::NamespacesValidation { index: 0, .. }),
        "envPassthrough collision must use NamespacesValidation at index 0: {err}"
    );
    assert!(
        rendered.contains("doc-validation: namespaces[0]:"),
        "rendered error must name the namespaces position: {rendered}"
    );
    assert!(
        rendered.contains("ns"),
        "error must name the colliding key: {rendered}"
    );
    assert!(
        rendered.contains("envPassthrough name"),
        "error must name the reserved envPassthrough declaration: {rendered}"
    );
    assert!(
        !rendered.contains("scenario["),
        "document-level namespaces error must not render under scenario[: {rendered}"
    );

    // (c) namespace bindVar equals a partner bindVar. The partner walk
    // precedes Phase B over the same bindings, so this collision renders
    // action-indexed (`scenario[i]`), never under `namespaces[i]`.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: a
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:9999/hook
      provisioning: harness
      bindVar: ns
"#,
    )
    .expect_err("namespace bindVar must not shadow a partner bindVar");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::Validation { index: 0, .. }),
        "partner collision must render action-indexed: {err}"
    );
    assert!(
        rendered.starts_with("doc-validation: scenario[0]:"),
        "partner collision must render under scenario[0]: {rendered}"
    );
    assert!(
        rendered.contains("ns"),
        "error must name the colliding key: {rendered}"
    );
    assert!(
        rendered.contains("127.0.0.1:9999/hook"),
        "error must name the endpoint: {rendered}"
    );

    // Reverse direction: the partner bindVar equals a declared
    // namespace bindVar (the same equality, checked from the
    // partner-vs-namespace walk; renders action-indexed, never under
    // `namespaces[i]`).
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- send:
    to:
      endpoint: http://127.0.0.1:9999/hook
      provisioning: harness
      bindVar: ns
namespaces:
- bindVar: ns
  base: a
"#,
    )
    .expect_err("partner bindVar must not shadow a declared namespace bindVar");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::Validation { index: 0, .. }),
        "reverse partner collision must render action-indexed: {err}"
    );
    assert!(
        rendered.starts_with("doc-validation: scenario[0]:"),
        "reverse partner collision must render under scenario[0]: {rendered}"
    );
    assert!(
        rendered.contains("ns"),
        "error must name the colliding key: {rendered}"
    );
    assert!(
        rendered.contains("127.0.0.1:9999/hook"),
        "error must name the endpoint: {rendered}"
    );
}

/// Namespace bindVars are reserved against the inbound listener's
/// bindVar too: a document `namespaces:` entry of the same name is
/// rejected at load naming the entry position.
/// Feature-gated: without `http` the `inbound:` declaration itself is
/// rejected first (demand-gated activation), so the collision never
/// surfaces.
#[cfg(feature = "http")]
#[test]
fn namespace_rejects_inbound_bindvar_collision() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
inbound:
  bindVar: ns
namespaces:
- bindVar: ns
  base: a
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("namespace bindVar must not shadow the inbound bindVar");
    let rendered = err.to_string();
    assert!(
        matches!(err, DocError::NamespacesValidation { index: 0, .. }),
        "inbound collision must use NamespacesValidation at index 0: {err}"
    );
    assert!(
        rendered.contains("doc-validation: namespaces[0]:"),
        "rendered error must name the namespaces position: {rendered}"
    );
    assert!(
        rendered.contains("inbound bindVar"),
        "error must name the inbound bindVar reservation: {rendered}"
    );
    assert!(
        rendered.contains("\"ns\""),
        "error must name the colliding bindVar: {rendered}"
    );
    assert!(
        !rendered.contains("scenario["),
        "document-level namespaces error must not render under scenario[: {rendered}"
    );
}

/// A valid namespace entry parses into `doc.namespaces`; the minted
/// map is harness-written and stays empty after parse.
#[test]
fn namespace_parses_and_defaults_empty_minted() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect("a valid namespace entry must parse");
    assert_eq!(doc.namespaces.len(), 1, "one binding must be declared");
    assert_eq!(doc.namespaces[0].bind_var, "ns");
    assert_eq!(doc.namespaces[0].base, "112");
    assert!(
        doc.minted_namespaces.is_empty(),
        "the parser never fills the harness-written minted map"
    );
}

/// A namespace item carries exactly `bindVar` and `base`; any other key
/// is rejected naming the key.
#[test]
fn namespace_raw_item_unknown_key_rejected() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: a
  extra: 1
scenario:
- sleep:
    duration: 1s
"#,
    )
    .expect_err("an unknown namespace key must fail at load");
    let rendered = err.to_string();
    assert!(
        rendered.contains("doc-validation: namespaces[0]:"),
        "unknown key must render at the Phase A entry position: {rendered}"
    );
    assert!(
        !rendered.contains("scenario["),
        "document-level namespaces error must not render under scenario[: {rendered}"
    );
    assert!(
        rendered.contains("extra"),
        "error must name the unknown key: {rendered}"
    );
    assert!(
        rendered.contains("doc-validation"),
        "error must name the doc-validation class: {rendered}"
    );
}

// -------------------------------------------------------------------------
// Redis unlink-prefix teardown (bd rc-ql8eq, task 4.1)
// -------------------------------------------------------------------------

/// A `redis:` item may declare `unlinkPrefix` instead of `del`; the
/// template's NAME must be a DECLARED namespace bindVar. Literals,
/// document env keys, default constructs, a second reference, and
/// unknown names are load-time grammar defects in every build.
#[test]
fn unlink_prefix_must_start_with_a_declared_binding() {
    // A literal prefix is not a template at all.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '112~it~x'
"#,
    )
    .expect_err("a literal template must fail at load");
    let rendered = err.to_string();
    assert!(
        rendered.contains("112~it~x"),
        "error must name the template: {rendered}"
    );
    assert!(
        rendered.contains("must start with"),
        "error must name the template grammar: {rendered}"
    );

    // An `env:` key is not a namespace bindVar, even when declared.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
env:
  SOME_ENV_KEY: fixture
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:SOME_ENV_KEY}'
"#,
    )
    .expect_err("an env key that is not a namespace bindVar must fail");
    assert!(
        err.to_string().contains("SOME_ENV_KEY"),
        "error must name the unknown NAME: {err}"
    );

    // A default construct inside the NAME segment is banned; the `:-`
    // suffix form is the next test.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:ns:-fallback}'
"#,
    )
    .expect_err("a default construct in the NAME segment must fail");
    assert!(
        err.to_string().contains("default construct"),
        "error must name the default construct: {err}"
    );

    // Exactly one reference: a second `${` anywhere is banned.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:ns}${env:ns}'
"#,
    )
    .expect_err("a second reference must fail");
    assert!(
        err.to_string().contains("second `${`"),
        "error must name the second reference: {err}"
    );

    // Unknown NAME.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:NOT_DECLARED}'
"#,
    )
    .expect_err("an undeclared NAME must fail");
    assert!(
        err.to_string().contains("NOT_DECLARED"),
        "error must name the undeclared NAME: {err}"
    );
}

/// `unlinkPrefix` is finally-only. A valid entry in `scenario:` fails
/// with the POSITION error, never the demand-gate error, even in a
/// featureless build: grammar -> position check -> demand gate.
#[test]
fn unlink_prefix_is_rejected_outside_finally() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- redis:
    datasource: cache
    unlinkPrefix: '${env:ns}:state:'
"#,
    )
    .expect_err("unlinkPrefix must be rejected in the scenario list");
    match &err {
        DocError::Validation { index, message } => {
            assert_eq!(*index, 0, "error must name the scenario position");
            assert!(
                message.contains("unlinkPrefix"),
                "message must name the action: {message}"
            );
            assert!(
                message.contains("finally-only"),
                "message must state the finally-only law: {message}"
            );
            assert!(
                !message.contains("requires the `redis` feature"),
                "the position check must precede the demand gate: {message}"
            );
        }
        other => panic!("expected Validation, got {other:?}"),
    }
    assert!(
        err.to_string().contains("scenario[0]"),
        "rendered error must name the scenario position: {err}"
    );
}

/// A structurally valid unlink-prefix entry in `finally:` reaches the
/// demand gate in a featureless build (grammar first, then the gate).
#[cfg(not(feature = "redis"))]
#[test]
fn unlink_prefix_valid_entry_demand_gates_featureless() {
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:ns}:state:'
"#,
    )
    .expect_err("parse must fail without the redis feature");
    match &err {
        DocError::FinallyValidation { index, message } => {
            assert_eq!(*index, 0, "error must name the finally position");
            assert!(
                message.contains("requires the `redis` feature"),
                "message must carry the demand-gate text: {message}"
            );
        }
        other => panic!("expected FinallyValidation, got {other:?}"),
    }
    assert!(
        err.to_string().contains("finally[0]"),
        "rendered error must name the finally position: {err}"
    );
}

/// A redis-enabled build loads the valid entry in `finally:`.
#[cfg(feature = "redis")]
#[test]
fn unlink_prefix_parses_in_finally_when_redis_feature_on() {
    let doc = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:ns}:state:'
"#,
    )
    .expect("a valid unlink-prefix entry must parse");
    let finally = doc.finally.expect("declared finally list must parse");
    match finally.first().expect("first entry") {
        ScenarioAction::RedisUnlinkPrefix {
            datasource,
            template,
        } => {
            assert_eq!(datasource, "cache");
            assert_eq!(template, "${env:ns}:state:");
        }
        other => panic!("expected RedisUnlinkPrefix, got {other:?}"),
    }
}

/// The `:-` ban applies to the NAME segment only: the suffix is free
/// text and may contain `:-` literally. Featureless builds reach the
/// demand gate (proving grammar passed); redis builds load.
#[test]
fn unlink_prefix_suffix_may_contain_colon_default_literal() {
    let result = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '${env:ns}:-x'
"#,
    );
    #[cfg(feature = "redis")]
    {
        let doc = result.expect("a literal `:-` suffix must parse");
        let finally = doc.finally.expect("declared finally list must parse");
        assert!(
            matches!(
                finally.first(),
                Some(ScenarioAction::RedisUnlinkPrefix { template, .. })
                    if template == "${env:ns}:-x"
            ),
            "the literal suffix must survive: {finally:?}"
        );
    }
    #[cfg(not(feature = "redis"))]
    {
        let err = result.expect_err("featureless builds fail at the demand gate");
        let rendered = err.to_string();
        assert!(
            rendered.contains("requires the `redis` feature"),
            "the grammar must pass and the demand gate must fire: {rendered}"
        );
        assert!(
            !rendered.contains("default construct"),
            "a suffix `:-` is not a NAME default construct: {rendered}"
        );
    }
}

/// Redis glob metacharacters in the suffix are load-time grammar
/// defects in every build, naming the metacharacter.
#[test]
fn unlink_prefix_rejects_glob_metacharacters_in_suffix() {
    let cases = [
        ("${env:ns}a*b", '*'),
        ("${env:ns}a?b", '?'),
        ("${env:ns}a[b", '['),
        ("${env:ns}a]b", ']'),
        ("${env:ns}a\\b", '\\'),
        ("${env:ns}a^b", '^'),
    ];
    for (template, found) in cases {
        let fixture = format!(
            r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- sleep:
    duration: 1s
finally:
- redis:
    datasource: cache
    unlinkPrefix: '{template}'
"#
        );
        let err =
            parse_case(&fixture).expect_err("a glob metacharacter in the suffix must fail at load");
        let rendered = err.to_string();
        assert!(
            rendered.contains("metacharacter"),
            "template `{template}` must fail on the glob law: {rendered}"
        );
        assert!(
            rendered.contains(&format!("`{found}`")),
            "error must name the metacharacter `{found}`: {rendered}"
        );
    }
}

/// Exactly one of `del` and `unlinkPrefix` is declared per `redis:`
/// item, and a `del`-only document still parses into `RedisDel`.
#[test]
fn unlink_prefix_one_of_del_or_unlink_prefix() {
    // Both fields: the one-of rule names the action index.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
namespaces:
- bindVar: ns
  base: "112"
scenario:
- redis:
    datasource: cache
    del: [k1]
    unlinkPrefix: '${env:ns}:state:'
"#,
    )
    .expect_err("declaring both action fields must fail");
    let rendered = err.to_string();
    assert!(
        rendered.contains("exactly one"),
        "error must name the one-of rule: {rendered}"
    );
    assert!(
        rendered.contains("scenario[0]"),
        "error must name the action index: {rendered}"
    );

    // Neither field: the one-of rule names both accepted fields.
    let err = parse_case(
        r#"
routeFiles: [routes.yaml]
scenario:
- redis:
    datasource: cache
"#,
    )
    .expect_err("declaring neither action field must fail");
    let rendered = err.to_string();
    assert!(
        rendered.contains("exactly one"),
        "error must name the one-of rule: {rendered}"
    );
    assert!(
        rendered.contains("`del`") && rendered.contains("`unlinkPrefix`"),
        "error must name both accepted fields: {rendered}"
    );

    // Regression guard on the Option migration: a `del`-only document
    // parses identically into the delete twin.
    #[cfg(feature = "redis")]
    {
        let doc = parse_case(
            r#"
routeFiles: [routes.yaml]
scenario:
- redis:
    datasource: cache
    del:
    - k1
    - k2
"#,
        )
        .expect("a del-only document must still parse");
        match doc.scenario.first().expect("one action") {
            ScenarioAction::RedisDel { datasource, keys } => {
                assert_eq!(datasource, "cache");
                assert_eq!(keys, &vec!["k1".to_string(), "k2".to_string()]);
            }
            other => panic!("expected RedisDel, got {other:?}"),
        }
    }
}
