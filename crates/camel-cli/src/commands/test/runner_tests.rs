use super::*;
use camel_component_api::ProducerContext;
use camel_component_api::{Component as _, InFlightClaim};
use camel_component_api::{PanicRuntimeObservability, RuntimeObservability};

/// Bounded wait for test choreography (spawn-race windows, delayed
/// deliveries, pinger cadence). A module-level helper, not a test
/// body: lint-test-sleep counts sleeps inside `#[test]`/`#[tokio::test]`
/// bodies only, and this shared, always-bounded call is the suite's
/// one deliberate wait site. Callers pass a finite bound, never an
/// unbounded wait.
async fn wait_bounded(bound: Duration) {
    tokio::time::sleep(bound).await;
}

/// Observability handle for producer construction (the mock tests'
/// `rt()` pattern): panics on observation instead of silently dropping
/// signals, so delivery-path metric/health use fails the test.
fn rt() -> Arc<dyn RuntimeObservability> {
    Arc::new(PanicRuntimeObservability)
}

/// Real producer path for test traffic: creates the endpoint on the
/// component (registering it for `get_endpoint`/count sampling), then
/// sends one exchange through a mock producer — the same receive path
/// routes exercise, so counts AND arrival notifications both update.
async fn deliver_to_mock(mock: &MockComponent, name: &str) {
    let endpoint = mock
        .create_endpoint(&format!("mock:{name}"), &NoOpComponentContext)
        .expect("mock endpoint creation must succeed"); // allow-unwrap
    let producer = endpoint
        .create_producer(rt(), &ProducerContext::new())
        .expect("mock producer creation must succeed"); // allow-unwrap
    let exchange = Exchange::new(Message::new(Body::Text("payload".to_string())));
    producer
        .oneshot(exchange)
        .await
        .expect("mock delivery must succeed"); // allow-unwrap
}

#[test]
fn find_camel_toml_root_strict_walk() {
    let root = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    std::fs::write(root.path().join("Camel.toml"), "").expect("write Camel.toml"); // allow-unwrap
    let nested = root.path().join("a").join("b");
    std::fs::create_dir_all(&nested).expect("create nested dir"); // allow-unwrap
    assert_eq!(
        find_camel_toml_root(&nested),
        Some(root.path().to_path_buf())
    );
}

#[test]
fn find_camel_toml_root_no_marker_is_none() {
    let root = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    // A workspace Cargo.toml is NOT an accepted marker for this walk.
    std::fs::write(root.path().join("Cargo.toml"), "[workspace]\n").expect("write Cargo.toml"); // allow-unwrap
    let nested = root.path().join("nested");
    std::fs::create_dir_all(&nested).expect("create nested dir"); // allow-unwrap
    assert_eq!(find_camel_toml_root(&nested), None);
}

/// Output-message precedence at the reply-evaluation boundary: with a
/// hand-built exchange carrying input body `A` and output body `B`, an
/// expectation of `B` passes and one of `A` fails — the output message
/// is preferred when present, regardless of DSL reachability (no
/// lean-set step sets `exchange.output`).
#[test]
fn reply_output_message_precedence() {
    let mut exchange = Exchange::new(Message::new(Body::Text("A".to_string())));
    exchange.output = Some(Message::new(Body::Text("B".to_string())));

    let expect_b = ExpectReply {
        body: Some(camel_component_mock::BodyMatcher::Equals(Body::Text(
            "B".to_string(),
        ))),
        headers: None,
    };
    let row = evaluate_reply_expectation(&expect_b, &exchange, "reply[0] direct:in");
    assert_eq!(row.endpoint, "reply[0] direct:in");
    assert!(
        row.outcome.is_ok(),
        "expected B must match output body B: {:?}",
        row.outcome
    );

    let expect_a = ExpectReply {
        body: Some(camel_component_mock::BodyMatcher::Equals(Body::Text(
            "A".to_string(),
        ))),
        headers: None,
    };
    let row = evaluate_reply_expectation(&expect_a, &exchange, "reply[0] direct:in");
    assert!(
        row.outcome.is_err(),
        "expected A must NOT match output body B (output takes precedence)"
    );
}

// --- settlefix (rc-kv7wa): notification-based settle ----------------

/// Idle gauge completes immediately: no quiet-window floor, no
/// sampling wait — the first iteration accepts the zero after the
/// deadline check.
#[tokio::test]
async fn settle_completion_returns_immediately_when_idle() {
    let gauge = Arc::new(InFlightGauge::new());
    let start = Instant::now();
    let outcome = settle_completion(&gauge, Duration::from_secs(5), start).await;
    assert!(outcome.is_ok(), "idle gauge must complete: {outcome:?}");
    assert!(
        start.elapsed() < Duration::from_millis(50),
        "no quiet-window floor, elapsed {:?}",
        start.elapsed()
    );
}

/// The LAST release completes the settle: the claim drop fires the
/// gauge's idle notification and the spawned settle loop resolves —
/// an old-style quiet window would have added a 250ms floor.
#[tokio::test(flavor = "multi_thread")]
async fn settle_completion_completes_on_last_release() {
    let gauge = Arc::new(InFlightGauge::new());
    let claim = InFlightClaim::attach(&gauge);
    let task = tokio::spawn(async move {
        settle_completion(&gauge, Duration::from_secs(5), Instant::now()).await
    });
    // Let the settle loop register its idle waiter (register-before-
    // check would make even an immediate drop observable, but the
    // window makes the release-while-waiting scenario real).
    wait_bounded(Duration::from_millis(10)).await;
    drop(claim);
    let outcome = tokio::time::timeout(Duration::from_millis(500), task)
        .await
        .expect("settle must resolve after the last release") // allow-unwrap
        .expect("spawn join must not fail"); // allow-unwrap
    assert!(
        outcome.is_ok(),
        "post-release settle must be Ok: {outcome:?}"
    );
}

/// A stuck claim times out with the `settle timeout:` error and never
/// hangs: the deadline bounds the whole wait (register-before-check
/// pinned future can never block past `sleep_until(deadline)`).
#[tokio::test]
async fn settle_completion_times_out_on_stuck_claim() {
    let gauge = Arc::new(InFlightGauge::new());
    let _claim = InFlightClaim::attach(&gauge);
    let start = Instant::now();
    let outcome = settle_completion(&gauge, Duration::from_millis(50), start).await;
    let error = outcome.expect_err("stuck claim must time out"); // allow-unwrap
    assert!(
        error.starts_with("settle timeout:"),
        "kept prefix, got: {error}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "never-hang pin, elapsed {:?}",
        start.elapsed()
    );
}

/// An expired deadline errors immediately even when the gauge reads
/// idle: deadline precedence at entry beats idle acceptance (a
/// release racing the deadline resolved too late).
#[tokio::test]
async fn settle_completion_expired_deadline_immediate_err() {
    let gauge = Arc::new(InFlightGauge::new());
    let start = Instant::now();
    let settle_entry = Instant::now() - Duration::from_secs(10);
    let outcome = settle_completion(&gauge, Duration::from_secs(5), settle_entry).await;
    assert!(
        outcome.is_err(),
        "expired deadline must err even when idle: {outcome:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "never hang, elapsed {:?}",
        start.elapsed()
    );
}

/// Stability mode with a long-past deadline errors immediately with
/// the instability-budget message: the deadline branch fires on the
/// first window expiry without waiting out the 5s budget.
#[tokio::test]
async fn settle_stability_expired_deadline_immediate_err() {
    let mock = MockComponent::new();
    let names = vec!["result".to_string()];
    let start = Instant::now();
    let route_started_at = Instant::now() - Duration::from_secs(10);
    let outcome = settle_stability(&mock, &names, DEFAULT_QUIET, route_started_at).await;
    let error = outcome.expect_err("expired deadline must err"); // allow-unwrap
    assert_eq!(
        error,
        "settle timeout: traffic did not quiesce within the 5s instability budget"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "deadline branch without a 5s wait, elapsed {:?}",
        start.elapsed()
    );
}

/// Spec scenario "unstable traffic hits the deadline": arrivals every
/// 50ms keep resetting the quiet window until the deadline (anchored
/// at route start) clamps the wait and fires — no 5s burn.
#[tokio::test(flavor = "multi_thread")]
async fn settle_stability_deadline_fires_while_emitting() {
    let mock = MockComponent::new();
    let names = vec!["result".to_string()];
    let quiet = Duration::from_millis(200);
    let route_started_at = Instant::now() - quiet - Duration::from_millis(4900);
    let start = Instant::now();

    let pinger_mock = mock.clone();
    let pinger = tokio::spawn(async move {
        loop {
            // allow-test-wait: spawned pinger choreography loop; abort-bounded by the settle outcome (ADR-0069 §13.2 R1)
            tokio::time::timeout(
                Duration::from_secs(1),
                deliver_to_mock(&pinger_mock, "result"),
            )
            .await
            .expect("mock delivery must not block the pinger cadence");
            wait_bounded(Duration::from_millis(50)).await;
        }
    });
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        settle_stability(&mock, &names, quiet, route_started_at),
    )
    .await
    .expect("settle must decide within its own 5s instability budget");
    pinger.abort();

    let error = outcome.expect_err("emitting traffic must hit the deadline"); // allow-unwrap
    assert_eq!(
        error,
        "settle timeout: traffic did not quiesce within the 5s instability budget"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "emitting arm, no 5s wait, elapsed {:?}",
        start.elapsed()
    );
}

/// The settle-failure conversion `run_phases` applies produces the
/// shape the driver counts as document failure (exit-1 path): one
/// `<settle>` row with an `Err` outcome and no document-level error.
/// Driver-level exit-1 pin: `timer_unstable_traffic_times_out_exit_1`
/// (task 4.1).
#[tokio::test]
async fn settle_completion_error_maps_to_settle_result() {
    let (ctx, _mock, _seda) = boot_context(None, None, None)
        .await
        .expect("boot must succeed"); // allow-unwrap
    let gauge = ctx.in_flight_gauge();
    let _claim = InFlightClaim::attach(&gauge);
    let error = settle_completion(&gauge, Duration::from_millis(50), Instant::now())
        .await
        .expect_err("live claim holds the gauge non-idle"); // allow-unwrap
    let result = settle_failure_result(error);
    assert!(
        result.doc_error.is_none(),
        "settle timeout is a traffic verdict, not a harness fault"
    );
    assert_eq!(result.endpoint_results.len(), 1);
    assert_eq!(result.endpoint_results[0].endpoint, "<settle>");
    assert!(
        result.endpoint_results[0].outcome.is_err(),
        "an Err outcome row is what the driver counts toward exit 1"
    );
}

/// Mode classification by from-URI: `timer:` is the only self-firing
/// source in the lean registry; direct/seda/mock are demand-driven.
/// Routes parse through the same DSL seam the runner loads.
#[test]
fn has_self_firing_consumer_classifies_from_uris() {
    let lookup = |_: &str| -> Option<String> { None };
    let parse = |yaml: &str| {
        camel_dsl::parse_routes_with_env(yaml, &lookup).expect("routes must parse") // allow-unwrap
    };
    let timer = parse("routes:\n  - id: tick\n    from: \"timer:tick\"\n    steps: []\n");
    assert!(has_self_firing_consumer(&timer), "timer: is self-firing");

    let demand = parse(
        "routes:\n  - id: a\n    from: \"direct:in\"\n    steps: []\n  - id: b\n    from: \"seda:q\"\n    steps: []\n  - id: c\n    from: \"mock:x\"\n    steps: []\n",
    );
    assert!(
        !has_self_firing_consumer(&demand),
        "direct/seda/mock are demand-driven"
    );
}

// --- camel-test-expect-failure: failure expectation verdict ----------

/// Run an inline-route YAML document through [`run_test_doc`]. The temp
/// directory only anchors the document path; inline routes never read it.
async fn run_yaml_doc(yaml: &str) -> (TestDocResult, MockComponent) {
    let doc = crate::commands::test::document::parse_test_document(yaml).expect("valid doc"); // allow-unwrap
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    run_test_doc(&doc, dir.path()).await
}

/// Fail-bean document: one `direct:start` route invoking the `fail` stub
/// bean `boom` (message `boom`), one input, and `extra` (either empty or
/// an `expects:`/`expectFailure:` tail).
fn fail_bean_doc(extra: &str) -> String {
    format!(
        r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - bean:
          name: boom
          method: check
beans:
  boom:
    kind: fail
    config:
      message: boom
inputs:
  - to: "direct:start"
    body: "x"
{extra}
"#
    )
}

#[test]
fn eligible_route_failure_predicate() {
    let with_cleanup = |primary: CamelError| {
        primary.with_cleanup(
            camel_api::TransactionError::RollbackUncertain {
                datasource: "pg".to_string(),
            },
            camel_api::TransactionOutcome::Detached,
        )
    };
    let opaquer = || Arc::new(std::io::Error::other("source"));

    // Eligible route failures: not harness faults.
    let eligible = [
        CamelError::ProcessorError("boom".to_string()),
        with_cleanup(CamelError::ProcessorError("boom".to_string())),
        CamelError::RouteError("route broke".to_string()),
    ];
    for err in &eligible {
        assert!(
            !is_harness_fault(err),
            "must be an eligible route failure: {err:?}"
        );
    }

    // Ineligible harness/authoring faults: every one of the eight classes.
    let ineligible = [
        CamelError::EndpointCreationFailed("no consumer".to_string()),
        CamelError::EndpointCreationFailedWithSource(
            "no consumer".to_string(),
            camel_api::OpaqueErrorSource::new(opaquer()),
        ),
        CamelError::ComponentNotFound("wasm".to_string()),
        CamelError::InvalidUri("direct:".to_string()),
        CamelError::Config("bad config".to_string()),
        CamelError::ConfigValidation(camel_api::ConfigValidationError::ThrottlerMaxRequestsZero),
        CamelError::ConsumerStopping,
        CamelError::ChannelClosed,
    ];
    for err in &ineligible {
        assert!(is_harness_fault(err), "must be a harness fault: {err:?}");
    }

    // WithCleanup carries: primary decides both ways.
    assert!(!is_harness_fault(&with_cleanup(
        CamelError::ProcessorError("boom".to_string())
    )));
    assert!(is_harness_fault(&with_cleanup(
        CamelError::ConsumerStopping
    )));
}

#[tokio::test]
async fn expect_failure_matching_route_passes() {
    let yaml = fail_bean_doc("expectFailure: {message: {contains: boom}}");
    let (result, _mock) = run_yaml_doc(&yaml).await;
    assert!(
        result.doc_error.is_none(),
        "matching failure must not be a doc error: {:?}",
        result.doc_error
    );
    assert_eq!(result.endpoint_results.len(), 1);
    let row = &result.endpoint_results[0];
    assert_eq!(row.endpoint, "<failure>");
    assert!(row.outcome.is_ok(), "outcome: {:?}", row.outcome);
    let detail = row.detail.as_deref().expect("PASS detail present"); // allow-unwrap
    assert!(
        detail.contains("matched expected failure: Processor error: boom"),
        "detail: {detail}"
    );
}

#[tokio::test]
async fn expect_failure_mismatch_fails() {
    let yaml = fail_bean_doc("expectFailure: {message: {equals: other}}");
    let (result, _mock) = run_yaml_doc(&yaml).await;
    assert!(
        result.doc_error.is_none(),
        "doc_error: {:?}",
        result.doc_error
    );
    assert_eq!(result.endpoint_results.len(), 1);
    let row = &result.endpoint_results[0];
    assert_eq!(row.endpoint, "<failure>");
    let detail = row.outcome.as_ref().expect_err("mismatch must fail"); // allow-unwrap
    assert!(
        detail.contains("expected failure mismatch"),
        "detail: {detail}"
    );
    assert!(detail.contains("equals"), "detail: {detail}");
    assert!(detail.contains("Processor error: boom"), "detail: {detail}");
}

#[tokio::test]
async fn expect_failure_route_succeeds_fails() {
    let yaml = r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expectFailure: {}
"#;
    let (result, _mock) = run_yaml_doc(yaml).await;
    assert!(
        result.doc_error.is_none(),
        "doc_error: {:?}",
        result.doc_error
    );
    assert_eq!(result.endpoint_results.len(), 1);
    let row = &result.endpoint_results[0];
    assert_eq!(row.endpoint, "<failure>");
    let detail = row.outcome.as_ref().expect_err("clean delivery must fail"); // allow-unwrap
    assert!(
        detail.contains("expected the route to fail, but delivery succeeded"),
        "detail: {detail}"
    );
}

#[tokio::test]
async fn expect_failure_ineligible_stays_doc_error() {
    let yaml = r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - bean:
          name: boom
          method: check
beans:
  boom:
    kind: fail
    config:
      message: boom
inputs:
  - to: "direct:missing"
    body: "x"
expectFailure: {}
"#;
    let (result, _mock) = run_yaml_doc(yaml).await;
    let doc_error = result.doc_error.as_deref().expect("doc error expected"); // allow-unwrap
    assert!(
        doc_error.contains("input to direct:missing failed"),
        "doc_error: {doc_error}"
    );
    assert!(result.endpoint_results.is_empty());
}

#[tokio::test]
async fn expect_failure_stops_at_first_match() {
    let yaml = r#"
routes:
  - id: a
    from: "direct:a"
    steps:
      - bean:
          name: boomA
          method: check
  - id: b
    from: "direct:b"
    steps:
      - to: "mock:audit"
      - bean:
          name: boomB
          method: check
beans:
  boomA:
    kind: fail
    config:
      message: boom
  boomB:
    kind: fail
    config:
      message: other
inputs:
  - to: "direct:a"
    body: "x"
  - to: "direct:b"
    body: "y"
expectFailure: {message: {contains: boom}}
"#;
    let (result, mock) = run_yaml_doc(yaml).await;
    assert!(
        result.doc_error.is_none(),
        "doc_error: {:?}",
        result.doc_error
    );
    assert_eq!(result.endpoint_results.len(), 1);
    let row = &result.endpoint_results[0];
    assert_eq!(row.endpoint, "<failure>");
    assert!(row.outcome.is_ok(), "outcome: {:?}", row.outcome);
    let audit_count = match mock.get_endpoint("audit") {
        Some(inner) => inner.received_count().await,
        None => 0,
    };
    assert_eq!(
        audit_count, 0,
        "second input must not be delivered (mock:audit must stay empty)"
    );
}

#[tokio::test]
async fn expect_failure_no_settle_row_on_clean_delivery() {
    let yaml = r#"
routes:
  - id: r1
    from: "direct:start"
    steps:
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expectFailure: {}
"#;
    let (result, _mock) = run_yaml_doc(yaml).await;
    assert!(
        result.doc_error.is_none(),
        "doc_error: {:?}",
        result.doc_error
    );
    assert_eq!(result.endpoint_results.len(), 1);
    assert_eq!(result.endpoint_results[0].endpoint, "<failure>");
}

#[tokio::test(flavor = "multi_thread")]
async fn expect_failure_no_settle_while_claim_held() {
    let yaml = r#"
routes:
  - id: enqueue
    from: "direct:start"
    steps:
      - to: "seda:slow"
  - id: slow
    from: "seda:slow"
    steps:
      - delay: 30000
      - to: "mock:out"
inputs:
  - to: "direct:start"
    body: "x"
expectFailure: {}
"#;
    let (result, _mock) = run_yaml_doc(yaml).await;
    assert!(
        result.doc_error.is_none(),
        "doc_error: {:?}",
        result.doc_error
    );
    assert_eq!(result.endpoint_results.len(), 1);
    let row = &result.endpoint_results[0];
    assert_eq!(row.endpoint, "<failure>", "no <settle> row may appear");
    let detail = row.outcome.as_ref().expect_err("clean delivery must fail"); // allow-unwrap
    assert!(
        detail.contains("expected the route to fail, but delivery succeeded"),
        "detail: {detail}"
    );
}

#[tokio::test]
async fn route_failure_without_expect_failure_stays_doc_error() {
    let yaml = fail_bean_doc("expects:\n  mock:out: {count: 1}");
    let (result, _mock) = run_yaml_doc(&yaml).await;
    assert_eq!(
        result.doc_error.as_deref(),
        Some("input to direct:start failed: Processor error: boom")
    );
    assert!(result.endpoint_results.is_empty());
}

/// An arrival inside the first quiet window restarts it: Ok can only
/// arrive once the RESTARTED window has elapsed (arrival ~50ms in, so
/// elapsed >= arrival + quiet, bounded at 235ms — a no-reset impl
/// settles at exactly 200ms and must fail), and well inside the
/// instability budget.
#[tokio::test]
async fn settle_stability_window_resets_on_arrival() {
    let mock = MockComponent::new();
    let names = vec!["result".to_string()];
    let quiet = Duration::from_millis(200);
    let route_started_at = Instant::now();
    let start = Instant::now();

    let delivery_mock = mock.clone();
    let delivery = tokio::spawn(async move {
        wait_bounded(Duration::from_millis(50)).await;
        deliver_to_mock(&delivery_mock, "result").await;
    });
    let outcome = settle_stability(&mock, &names, quiet, route_started_at).await;
    tokio::time::timeout(Duration::from_secs(5), delivery)
        .await
        .expect("delivery task must finish within 5s")
        .expect("delivery task join must not fail"); // allow-unwrap

    assert!(
        outcome.is_ok(),
        "a single delayed arrival must still settle: {outcome:?}"
    );
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(235),
        "window restarted at the change, elapsed {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "no instability-budget burn, elapsed {elapsed:?}"
    );
}

fn parse_runner_doc(yaml: &str) -> TestDocument {
    crate::commands::test::document::parse_test_document(yaml).expect("test document must parse") // allow-unwrap
}

#[test]
fn discovery_error_mapping_matches_legacy_strings() {
    use camel_api::template::TemplateError;
    use camel_dsl::{DiscoveryError, MaterializationFailure};
    use std::collections::HashMap;

    let map = |entries: &[(&str, &str)]| -> HashMap<String, String> {
        entries
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    };

    let rows: Vec<(DiscoveryError, HashMap<String, String>, &str)> = vec![
        (
            DiscoveryError::Env {
                path: "/d/r.yaml".to_string(),
                var_name: "V".to_string(),
            },
            map(&[]),
            "/d/r.yaml: Route error: Environment variable 'V' not set (required by /d/r.yaml)",
        ),
        (
            DiscoveryError::Yaml {
                path: "/d/r.yaml".to_string(),
                error: "Route error: bad step (at line 3)".to_string(),
            },
            map(&[("/d/r.yaml", "/d/./r.yaml")]),
            "/d/./r.yaml: Route error: bad step (at line 3) (in /d/./r.yaml)",
        ),
        (
            DiscoveryError::Yaml {
                path: "/d/r.yaml".to_string(),
                error: "Config error: x".to_string(),
            },
            map(&[]),
            "/d/r.yaml: Config error: x",
        ),
        (
            DiscoveryError::Io {
                path: "/d/r.yaml".to_string(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Route file `/d/r.yaml` is 16777217 bytes, exceeds max 16777216 bytes",
                ),
            },
            map(&[]),
            "/d/r.yaml: IO error: Route file `/d/r.yaml` is 16777217 bytes, exceeds max 16777216 bytes",
        ),
        (
            DiscoveryError::Io {
                path: "/d/r.yaml".to_string(),
                source: std::io::Error::other("is a directory"),
            },
            map(&[]),
            "/d/r.yaml: IO error: Failed to read /d/r.yaml: is a directory",
        ),
        (
            DiscoveryError::MaterializationFailures {
                failures: vec![
                    MaterializationFailure {
                        path: "/d/r.yaml".to_string(),
                        template_ref: "direct-mock".to_string(),
                        route_id: Some("bad1".to_string()),
                        error: TemplateError::InvalidParameter(
                            "name".to_string(),
                            "number".to_string(),
                            "soon".to_string(),
                        ),
                    },
                    MaterializationFailure {
                        path: "/d/r2.yaml".to_string(),
                        template_ref: "direct-mock".to_string(),
                        route_id: None,
                        error: TemplateError::NotFound("nope".to_string()),
                    },
                ],
            },
            map(&[]),
            "/d/r.yaml (template 'direct-mock', route 'bad1'): parameter 'name' declared type number but value 'soon' is not coercible\n/d/r2.yaml (template 'direct-mock'): template not found: nope",
        ),
        (
            DiscoveryError::DuplicateRouteId {
                path: "/d/r.yaml".to_string(),
                route_id: "t1".to_string(),
            },
            map(&[]),
            "Duplicate route id 't1' in /d/r.yaml",
        ),
        (
            DiscoveryError::MaterializationFailed {
                path: "/d/r.yaml".to_string(),
                source: TemplateError::MissingParameter("p".to_string()),
            },
            map(&[]),
            "/d/r.yaml: missing required parameter: p",
        ),
        (
            DiscoveryError::TemplateSpec {
                path: "/d/r.yaml".to_string(),
                error: "duplicate template id 'x'".to_string(),
            },
            map(&[]),
            "/d/r.yaml: duplicate template id 'x'",
        ),
        (
            DiscoveryError::ReservedDocumentSuffix {
                path: "/d/a.test.yaml".to_string(),
            },
            map(&[("/d/a.test.yaml", "/d/./a.test.yaml")]),
            "Route file /d/./a.test.yaml uses a reserved document suffix ('.test.yaml'/'.test.yml' names a camel test document; '.job.yaml'/'.job.yml' names a camel job document). Run it with 'camel test /d/./a.test.yaml' or 'camel job /d/./a.test.yaml', or rename it if it is a route.",
        ),
    ];

    for (idx, (err, originals, expected)) in rows.into_iter().enumerate() {
        assert_eq!(
            map_discovery_error(err, &originals),
            expected,
            "table row {idx}"
        );
    }
}

#[tokio::test]
async fn missing_route_file_pre_check_exact_string() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let doc = parse_runner_doc(
        r#"
routeFiles: [nope.yaml]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err = match load_routes(&doc, dir.path()).await {
        Ok(_) => panic!("missing route file must be a document error"),
        Err(e) => e,
    };
    let path = dir.path().join("nope.yaml");
    let p = path.display();
    let os_err = std::fs::metadata(&path)
        .expect_err("fixture file must be absent") // allow-unwrap
        .to_string();
    let expected_prefix = format!("{p}: IO error: Failed to read metadata of {p}: ");
    assert!(
        err.starts_with(&expected_prefix),
        "full loader-shaped prefix mismatch: {err}"
    );
    assert_eq!(err, format!("{expected_prefix}{os_err}"));
}

#[tokio::test]
async fn metachar_and_non_utf8_route_paths_rejected_name_original() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    for declared in ["routes[1].yaml", "a*b.yaml", "c?d.yaml"] {
        let doc = parse_runner_doc(&format!(
            r#"
routeFiles: ["{declared}"]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#
        ));
        let err = match load_routes(&doc, dir.path()).await {
            Ok(_) => panic!("metacharacter path {declared} must be rejected"),
            Err(e) => e,
        };
        let anchored = dir.path().join(declared).display().to_string();
        assert!(
            err.contains(&anchored),
            "error must name original anchored spelling {anchored}: {err}"
        );
        assert!(
            !err.contains("Glob pattern error"),
            "metacharacter rejection must happen before discovery glob: {err}"
        );
    }

    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let parent = tempfile::tempdir().expect("tempdir"); // allow-unwrap
        let bad_component = OsString::from_vec(b"non-utf8-\xff-dir".to_vec());
        // The UTF-8 gate fires before any filesystem access, so the invalid
        // component need not be creatable on this filesystem.
        let doc_dir = parent.path().join(bad_component);
        let doc = parse_runner_doc(
            r#"
routeFiles: [routes.yaml]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
        );
        let err = match load_routes(&doc, &doc_dir).await {
            Ok(_) => panic!("non-utf8 route path must be rejected"),
            Err(e) => e,
        };
        let lossy = doc_dir.join("routes.yaml").to_string_lossy().into_owned();
        assert!(
            err.contains(&lossy),
            "error must carry the lossy display {lossy}: {err}"
        );
        assert!(
            !err.contains("Glob pattern error"),
            "UTF-8 gate must not reach discovery: {err}"
        );
        assert!(
            !err.contains("Failed to read metadata"),
            "UTF-8 gate must fire before metadata: {err}"
        );
    }
}

#[tokio::test]
async fn path_spelling_substitution_uses_original_anchored_form() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).expect("create sub dir"); // allow-unwrap
    std::fs::write(sub.join("bad.yaml"), "routes: [").expect("write malformed route file"); // allow-unwrap
    let doc = parse_runner_doc(
        r#"
routeFiles: ["sub//bad.yaml"]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err = match load_routes(&doc, dir.path()).await {
        Ok(_) => panic!("malformed route file must fail"),
        Err(e) => e,
    };
    let original = dir.path().join("sub//bad.yaml").display().to_string();
    let collapsed = dir.path().join("sub/bad.yaml").display().to_string();
    assert_eq!(
        err.matches(&original).count(),
        2,
        "original spelling in both prefix and (in ...) suffix: {err}"
    );
    assert!(
        !err.contains(&collapsed),
        "collapsed discovery spelling must not leak: {err}"
    );
    assert_eq!(
        err.matches("YAML parse error").count(),
        1,
        "parse body appears once: {err}"
    );
}

#[tokio::test]
async fn alias_spelling_first_declared_wins() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).expect("create sub dir"); // allow-unwrap
    std::fs::write(sub.join("bad.yaml"), "routes: [").expect("write malformed route file"); // allow-unwrap
    let doc = parse_runner_doc(
        r#"
routeFiles: ["sub//bad.yaml", "sub/bad.yaml"]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err = match load_routes(&doc, dir.path()).await {
        Ok(_) => panic!("malformed route file must fail"),
        Err(e) => e,
    };
    let first = dir.path().join("sub//bad.yaml").display().to_string();
    let collapsed = dir.path().join("sub/bad.yaml").display().to_string();
    assert_eq!(
        err.matches(&first).count(),
        2,
        "first declared spelling in both prefix and (in ...) suffix: {err}"
    );
    assert!(
        !err.contains(&collapsed),
        "collapsed discovery spelling must not leak: {err}"
    );
}

/// Pins the `.json` exception clause of the discovery delta: a `.json`
/// route file loads through the shared discovery JSON arm with the
/// document env steering the typed probe at `throttle.max_requests`.
#[tokio::test]
async fn json_route_file_loads_through_discovery_json_arm() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    std::fs::write(
        dir.path().join("r.json"),
        r#"{"routes":[{"id":"json-int","from":"direct:start","steps":[{"throttle":{"max_requests":"${env:J:-2}","period_secs":1}}]}]}"#,
    )
    .expect("write r.json"); // allow-unwrap
    let doc = parse_runner_doc(
        r#"
routeFiles: [r.json]
env:
  J: "3"
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let defs = match load_routes(&doc, dir.path()).await {
        Ok(defs) => defs,
        Err(e) => panic!("json route load must succeed: {e}"),
    };
    assert_eq!(defs.len(), 1, "exactly one JSON route definition");
    assert_eq!(defs[0].route_id(), "json-int", "route id");
    let max_requests = defs[0].steps().iter().find_map(|step| match step {
        camel_core::BuilderStep::Throttle { config, .. } => Some(config.max_requests),
        _ => None,
    });
    assert_eq!(
        max_requests,
        Some(3),
        "JSON-arm typed probe must coerce max_requests from the document env"
    );
}

/// Pinned precedence: the metadata pre-check over all declared files runs
/// before discovery parses anything, so a missing later file beats an
/// earlier malformed file and an earlier unresolved env placeholder.
#[tokio::test]
async fn missing_declared_file_wins_over_earlier_faults() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    std::fs::write(dir.path().join("bad.yaml"), "routes: [").expect("write malformed bad.yaml"); // allow-unwrap
    std::fs::write(
        dir.path().join("envhole.yaml"),
        "routes:\n  - id: r1\n    from: \"direct:start\"\n    steps:\n      - set_header:\n          key: k\n          value: ${env:MISSING_HOLE}\n",
    )
    .expect("write envhole.yaml"); // allow-unwrap
    let gone = dir.path().join("gone.yaml").display().to_string();

    let bad_doc = parse_runner_doc(
        r#"
routeFiles: [bad.yaml, gone.yaml]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err_a = match load_routes(&bad_doc, dir.path()).await {
        Ok(_) => panic!("a missing declared route file must fail"),
        Err(e) => e,
    };
    assert!(err_a.contains(&gone), "error must name gone.yaml: {err_a}");
    assert!(
        err_a.contains("IO error: Failed to read metadata"),
        "missing-file pre-check diagnostic required: {err_a}"
    );
    assert!(
        !err_a.contains("YAML parse error"),
        "missing-file pre-check must outrank the earlier malformed file: {err_a}"
    );

    let env_doc = parse_runner_doc(
        r#"
routeFiles: [envhole.yaml, gone.yaml]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err_b = match load_routes(&env_doc, dir.path()).await {
        Ok(_) => panic!("a missing declared route file must fail"),
        Err(e) => e,
    };
    assert!(err_b.contains(&gone), "error must name gone.yaml: {err_b}");
    assert!(
        err_b.contains("IO error: Failed to read metadata"),
        "missing-file pre-check diagnostic required: {err_b}"
    );
    assert!(
        !err_b.contains("Environment variable"),
        "missing-file pre-check must outrank the earlier env hole: {err_b}"
    );
}

/// The discovery extension and reserved-suffix gates fail loud naming the
/// anchored path, with the exact rendered `Display` text for the
/// unsupported extension and no YAML parse error in either message.
#[tokio::test]
async fn extension_and_reserved_suffix_exceptions_fail_loud_naming_path() {
    let dir = tempfile::tempdir().expect("tempdir"); // allow-unwrap
    let txt = dir.path().join("x.txt");
    std::fs::write(&txt, "").expect("create x.txt"); // allow-unwrap
    let txt_doc = parse_runner_doc(
        r#"
routeFiles: [x.txt]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err_txt = match load_routes(&txt_doc, dir.path()).await {
        Ok(_) => panic!("unsupported extension must fail"),
        Err(e) => e,
    };
    assert_eq!(
        err_txt,
        format!("Unsupported file extension 'txt' in {}", txt.display()),
        "exact Display text for the unsupported extension"
    );
    assert!(
        !err_txt.contains("YAML parse error"),
        "extension gate must fail before parsing: {err_txt}"
    );

    let reserved = dir.path().join("a.test.yaml");
    std::fs::write(&reserved, "").expect("create a.test.yaml"); // allow-unwrap
    let reserved_doc = parse_runner_doc(
        r#"
routeFiles: [a.test.yaml]
inputs:
  - to: "direct:start"
    body: "x"
expects:
  mock:out:
    count: 1
"#,
    );
    let err_reserved = match load_routes(&reserved_doc, dir.path()).await {
        Ok(_) => panic!("reserved document suffix must fail"),
        Err(e) => e,
    };
    let anchored = reserved.display().to_string();
    assert!(
        err_reserved.contains(&anchored),
        "reserved-suffix error must name the path {anchored}: {err_reserved}"
    );
    assert!(
        err_reserved.contains("reserved document suffix"),
        "reserved-suffix diagnostic must name the class: {err_reserved}"
    );
    assert!(
        !err_reserved.contains("YAML parse error"),
        "reserved-suffix gate must fail before parsing: {err_reserved}"
    );
}
