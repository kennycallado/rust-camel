//! Ingress + egress contract over the real compiled pipeline, with a scripted
//! upstream double. Runs natively; the same `Gateway` serves the Worker.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use camel_api::security_policy::Principal;
use camel_cf_spike::egress::{Upstream, UpstreamError, UpstreamRequest, UpstreamResponse};
use camel_cf_spike::gateway::{
    BuildError, Gateway, GatewayConfig, GatewayRequest, GatewayResponse,
};
use camel_core::route_capability::{Capability, ExecutionProfile, Requirement, Unavailability};

#[derive(Default)]
struct Recorded {
    calls: Mutex<Vec<UpstreamRequest>>,
    hung_dropped: AtomicBool,
    in_flight: AtomicUsize,
}

struct Fake(Arc<Recorded>);

struct DropFlag(Arc<Recorded>);
impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.hung_dropped.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl Upstream for Fake {
    fn has_binding(&self, binding: &str) -> bool {
        binding == "UPSTREAM"
    }

    async fn call(&self, request: UpstreamRequest) -> Result<UpstreamResponse, UpstreamError> {
        self.0.calls.lock().unwrap().push(request.clone());
        let body = String::from_utf8_lossy(&request.body).into_owned();
        let json = |status: u16, text: String| UpstreamResponse {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: text.into_bytes(),
        };
        if request.path_and_query == "/slow" {
            return Err(UpstreamError::Timeout);
        }
        if body.contains("\"sku\":\"hang\"") {
            let _flag = DropFlag(Arc::clone(&self.0));
            std::future::pending::<()>().await;
        }
        if body.contains("\"sku\":\"boom\"") {
            return Ok(json(500, "SECRET internal stack trace".into()));
        }
        if body.contains("\"sku\":\"conflict\"") {
            return Ok(json(409, "{\"detail\":\"SECRET dup\"}".into()));
        }
        self.0.in_flight.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
        Ok(json(
            200,
            format!(
                "{{\"path\":\"{}\",\"echo\":{body}}}",
                request.path_and_query
            ),
        ))
    }
}

fn principal(sub: &str, role: &str) -> Principal {
    Principal {
        subject: sub.into(),
        issuer: "test".into(),
        audience: vec![],
        scopes: vec![],
        roles: vec![role.into()],
        claims: serde_json::Value::Null,
    }
}

fn profile() -> ExecutionProfile {
    camel_cf_spike::gateway::worker_profile()
}

fn build_with(
    yaml: &str,
    profile: ExecutionProfile,
) -> (Result<Gateway, BuildError>, Arc<Recorded>) {
    let rec = Arc::new(Recorded::default());
    let gw = Gateway::build(GatewayConfig {
        routes_yaml: yaml,
        profile,
        upstream: Arc::new(Fake(Arc::clone(&rec))),
        credentials: vec![
            ("writer-token".into(), principal("alice", "order-writer")),
            ("writer2-token".into(), principal("carol", "order-writer")),
            ("reader-token".into(), principal("bob", "order-reader")),
        ],
        authenticator: None,
        max_request_bytes: 4096,
    });
    (gw, rec)
}

fn gateway() -> (Gateway, Arc<Recorded>) {
    let (gw, rec) = build_with(camel_cf_spike::ROUTES, profile());
    (
        gw.expect("shipped routes build under the worker profile"),
        rec,
    )
}

fn post(path: &str, token: Option<&str>, body: &str) -> GatewayRequest {
    let mut headers = vec![("content-type".to_string(), "application/json".to_string())];
    if let Some(t) = token {
        headers.push(("authorization".into(), format!("Bearer {t}")));
    }
    GatewayRequest {
        method: "POST".into(),
        path: path.into(),
        query: None,
        headers,
        body: body.as_bytes().to_vec(),
        scope: None,
    }
}

async fn serve(gw: &Gateway, req: GatewayRequest) -> GatewayResponse {
    gw.handle(req, std::future::pending()).await
}

fn text(r: &GatewayResponse) -> String {
    String::from_utf8_lossy(&r.body).into_owned()
}

#[tokio::test]
async fn authorized_request_runs_the_pipeline_and_reaches_the_upstream() {
    let (gw, rec) = gateway();
    let r = serve(
        &gw,
        post("/orders", Some("writer-token"), r#"{"amount":5,"sku":"a"}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", text(&r));
    let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(body["accepted"], true);
    assert_eq!(body["upstream"]["path"], "/orders");
    assert_eq!(body["upstream"]["echo"]["amount"], 5);
    let calls = rec.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].binding, "UPSTREAM");
    // Only allowlisted headers cross; the credential never does.
    assert!(calls[0].headers.iter().all(|(k, _)| k != "authorization"));
}

#[tokio::test]
async fn conditional_routing_picks_the_priority_path() {
    let (gw, _) = gateway();
    let r = serve(
        &gw,
        post(
            "/orders",
            Some("writer-token"),
            r#"{"amount":5,"tier":"gold"}"#,
        ),
    )
    .await;
    assert_eq!(r.status, 200, "{}", text(&r));
    assert!(text(&r).contains("/priority-orders"), "{}", text(&r));
}

#[tokio::test]
async fn invalid_request_is_a_business_error_and_never_reaches_the_upstream() {
    let (gw, rec) = gateway();
    let r = serve(
        &gw,
        post("/orders", Some("writer-token"), r#"{"amount":0}"#),
    )
    .await;
    // The shared business contract: `invalid-argument` maps to 400 and the
    // body is exactly the envelope, with no message or data.
    assert_eq!(r.status, 400, "{}", text(&r));
    assert_eq!(
        text(&r),
        r#"{"error":"INVALID_AMOUNT","kind":"invalid-argument"}"#
    );
    assert!(rec.calls.lock().unwrap().is_empty());

    // ADR-0096: a conversion failure in a user-authored step is a server
    // fault, exactly as on the native HTTP consumer.
    let r = serve(&gw, post("/orders", Some("writer-token"), "not json")).await;
    assert_eq!(r.status, 500, "{}", text(&r));
    assert!(text(&r).contains("conversion_failed"), "{}", text(&r));
    assert!(rec.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn authentication_and_authorization_are_enforced_before_the_route_runs() {
    let (gw, rec) = gateway();
    let body = r#"{"amount":5}"#;
    let unauthenticated = serve(&gw, post("/orders", None, body)).await;
    assert_eq!(unauthenticated.status, 401);
    assert!(
        unauthenticated
            .headers
            .iter()
            .any(|(k, v)| k == "www-authenticate" && v == "Bearer"),
        "{:?}",
        unauthenticated.headers
    );
    assert_eq!(
        serve(&gw, post("/orders", Some("nope"), body)).await.status,
        401
    );
    let denied = serve(&gw, post("/orders", Some("reader-token"), body)).await;
    assert_eq!(denied.status, 403, "{}", text(&denied));
    assert!(
        rec.calls.lock().unwrap().is_empty(),
        "denied before the upstream"
    );
    // The public route needs no credential.
    let health = serve(
        &gw,
        GatewayRequest {
            method: "GET".into(),
            path: "/health".into(),
            query: None,
            headers: vec![],
            body: vec![],
            scope: None,
        },
    )
    .await;
    assert_eq!((health.status, text(&health).as_str()), (200, "ok"));
}

#[tokio::test]
async fn upstream_failures_are_projected_without_leaking_upstream_detail() {
    let (gw, _) = gateway();
    for sku in ["boom", "conflict"] {
        let r = serve(
            &gw,
            post(
                "/orders",
                Some("writer-token"),
                &format!(r#"{{"amount":1,"sku":"{sku}"}}"#),
            ),
        )
        .await;
        assert_eq!(r.status, 502, "{sku}: {}", text(&r));
        assert!(!text(&r).contains("SECRET"), "{}", text(&r));
        assert!(text(&r).contains("upstream_failure"));
    }
    let timeout = serve(&gw, post("/slow", Some("writer-token"), "{}")).await;
    assert_eq!(timeout.status, 504, "{}", text(&timeout));
    assert!(text(&timeout).contains("upstream_timeout"));
}

#[tokio::test]
async fn client_headers_cannot_steer_the_destination() {
    let (gw, rec) = gateway();
    let mut req = post("/orders", Some("writer-token"), r#"{"amount":5}"#);
    for h in [
        "CamelHttpUri",
        "CamelHttpPath",
        "camelhttpquery",
        "x-forwarded-host",
    ] {
        req.headers
            .push((h.into(), "http://169.254.169.254/".into()));
    }
    let r = serve(&gw, req).await;
    assert_eq!(r.status, 200);
    let calls = rec.calls.lock().unwrap();
    assert_eq!(calls[0].path_and_query, "/orders");
    assert!(calls[0].headers.iter().all(|(k, _)| k == "content-type"));
}

#[tokio::test]
async fn dropping_the_request_cancels_the_in_flight_upstream_call() {
    let (gw, rec) = gateway();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let cancel = async move {
        let _ = rx.await;
    };
    let handle = serve_cancellable(
        &gw,
        post(
            "/orders",
            Some("writer-token"),
            r#"{"amount":1,"sku":"hang"}"#,
        ),
        cancel,
    );
    let driver = async {
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        let _ = tx.send(());
    };
    let (r, ()) = tokio::join!(handle, driver);
    assert_eq!(r.status, 499, "{}", text(&r));
    assert!(
        rec.hung_dropped.load(Ordering::SeqCst),
        "upstream future must be dropped"
    );
}

async fn serve_cancellable(
    gw: &Gateway,
    req: GatewayRequest,
    cancel: impl std::future::Future<Output = ()>,
) -> GatewayResponse {
    gw.handle(req, cancel).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_with_distinct_principals_do_not_mix() {
    let (gw, rec) = gateway();
    let gw = Arc::new(gw);
    let mut tasks = Vec::new();
    for i in 0..200 {
        let gw = Arc::clone(&gw);
        tasks.push(tokio::spawn(async move {
            let token = match i % 3 {
                0 => "writer-token",
                1 => "writer2-token",
                _ => "reader-token",
            };
            let body = format!(r#"{{"amount":{},"marker":"m{i}"}}"#, i + 1);
            let r = serve(&gw, post("/orders", Some(token), &body)).await;
            (i, token, r)
        }));
    }
    for t in tasks {
        let (i, token, r) = t.await.unwrap();
        if token == "reader-token" {
            assert_eq!(r.status, 403, "request {i}");
        } else {
            assert_eq!(r.status, 200, "request {i}: {}", text(&r));
            assert!(
                text(&r).contains(&format!("\"marker\":\"m{i}\"")),
                "request {i}: {}",
                text(&r)
            );
        }
    }
    assert_eq!(rec.in_flight.load(Ordering::SeqCst), 0);
    assert_eq!(rec.calls.lock().unwrap().len(), 134);
}

#[test]
fn unsupported_routes_are_rejected_at_load_with_typed_errors() {
    let yaml = r#"
routes:
  - id: bad
    from: "http://worker/bad"
    steps:
      - wire_tap: "cfbinding:UPSTREAM?path=/tap"
      - aggregate:
          header: K
      - to: "http://169.254.169.254/latest"
"#;
    let (gw, _) = build_with(yaml, profile());
    match gw {
        Err(BuildError::Capability(e)) => {
            let caps: Vec<_> = e
                .violations
                .iter()
                .map(|v| (v.requirement.clone(), v.kind))
                .collect();
            assert!(caps.contains(&(
                Requirement::Capability(Capability::DetachedTasks),
                Unavailability::AbsentFromBackend
            )));
            assert!(caps.contains(&(
                Requirement::Component("http".into()),
                Unavailability::NotConfigured
            )));
        }
        Err(other) => panic!("expected a typed capability error, got {other}"),
        Ok(_) => panic!("route with wire_tap must not build"),
    }
}

#[test]
fn hostile_egress_uris_fail_the_route_at_load() {
    for uri in [
        "cfbinding:UPSTREAM?path=/a/../b",
        "cfbinding:UPSTREAM?path=/x&followRedirects=true",
        "cfbinding:MISSING?path=/x",
    ] {
        let yaml = format!(
            "routes:\n  - id: r\n    from: \"http://worker/r\"\n    steps:\n      - to: \"{uri}\"\n"
        );
        let (gw, _) = build_with(&yaml, profile());
        assert!(
            matches!(gw, Err(BuildError::Route(_))),
            "{uri} must fail the route"
        );
    }
}

#[test]
fn the_four_panicking_eips_are_rejected_unless_the_host_provides_them() {
    let yaml = r#"
routes:
  - id: four
    from: "http://worker/four"
    steps:
      - delay:
          delay_ms: 5
      - split:
          expression: body_lines
          parallel: true
          steps:
            - set_body:
                value: x
"#;
    let strict = profile()
        .without(
            Capability::AsyncSleep,
            Unavailability::AbsentFromTarget,
            "no timers",
        )
        .without(
            Capability::ParallelBranches,
            Unavailability::AbsentFromBackend,
            "no concurrency",
        );
    assert!(matches!(
        build_with(yaml, strict).0,
        Err(BuildError::Capability(_))
    ));
    assert!(
        build_with(yaml, profile()).0.is_ok(),
        "the cooperative worker profile provides them"
    );
}

// ── Route matching ──────────────────────────────────────────────────────

const METHOD_ROUTES: &str = r#"
routes:
  - id: items-get
    from: "http://worker/items?httpMethodRestrict=GET"
    steps:
      - set_body:
          value: got
  - id: items-post
    from: "http://worker/items?httpMethodRestrict=POST"
    steps:
      - set_body:
          value: posted
  - id: any-thing
    from: "http://worker/thing"
    steps:
      - set_body:
          value: any
  - id: thing-put
    from: "http://worker/thing?httpMethodRestrict=PUT"
    steps:
      - set_body:
          value: put
"#;

fn request(method: &str, path: &str) -> GatewayRequest {
    GatewayRequest {
        method: method.into(),
        path: path.into(),
        query: None,
        headers: vec![],
        body: vec![],
        scope: None,
    }
}

#[tokio::test]
async fn the_same_path_dispatches_on_method() {
    let (gw, _) = build_with(METHOD_ROUTES, profile());
    let gw = gw.expect("distinct methods on one path are distinct routes");
    for (method, path, want) in [
        ("GET", "/items", "got"),
        ("POST", "/items", "posted"),
        ("post", "/items", "posted"),
        ("PUT", "/thing", "put"),
        ("GET", "/thing", "any"),
        ("DELETE", "/thing", "any"),
    ] {
        let r = serve(&gw, request(method, path)).await;
        assert_eq!(
            (r.status, text(&r).as_str()),
            (200, want),
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn a_path_served_only_for_other_methods_is_405_with_allow() {
    let (gw, _) = build_with(METHOD_ROUTES, profile());
    let gw = gw.expect("builds");
    let r = serve(&gw, request("DELETE", "/items")).await;
    assert_eq!(r.status, 405, "{}", text(&r));
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "allow" && v == "GET, POST"),
        "{:?}",
        r.headers
    );
    assert_eq!(serve(&gw, request("GET", "/nope")).await.status, 404);
}

#[test]
fn two_routes_for_the_same_path_and_method_are_rejected_at_load() {
    for (a, b) in [
        ("?httpMethodRestrict=GET", "?httpMethodRestrict=get"),
        ("", ""),
    ] {
        let yaml = format!(
            "routes:\n  - id: a\n    from: \"http://worker/x{a}\"\n    steps:\n      - set_body:\n          value: 1\n  - id: b\n    from: \"http://worker/x{b}\"\n    steps:\n      - set_body:\n          value: 2\n"
        );
        match build_with(&yaml, profile()).0 {
            Err(BuildError::Route(e)) => {
                assert!(e.to_string().contains("both serve"), "{e}");
            }
            Err(other) => panic!("expected a route error, got {other}"),
            Ok(_) => panic!("duplicate ({a}) must not build"),
        }
    }
}

// ── Cancellation ────────────────────────────────────────────────────────

struct HangingAuth(Arc<AtomicBool>);

struct AuthDropFlag(Arc<AtomicBool>);
impl Drop for AuthDropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl camel_auth::TokenAuthenticator for HangingAuth {
    async fn authenticate_bearer(&self, _token: &str) -> Result<Principal, camel_api::CamelError> {
        let _flag = AuthDropFlag(Arc::clone(&self.0));
        std::future::pending::<()>().await;
        unreachable!()
    }
}

/// A remote authenticator awaits I/O: the client leaving during
/// authentication must drop that await, not wait for it.
#[tokio::test]
async fn cancellation_reaches_an_authenticator_that_is_awaiting() {
    let dropped = Arc::new(AtomicBool::new(false));
    let gw = Gateway::build(GatewayConfig {
        routes_yaml: camel_cf_spike::ROUTES,
        profile: profile(),
        upstream: Arc::new(Fake(Arc::new(Recorded::default()))),
        credentials: vec![],
        authenticator: Some(Arc::new(HangingAuth(Arc::clone(&dropped)))),
        max_request_bytes: 4096,
    })
    .unwrap_or_else(|e| panic!("builds: {e}"));
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let cancel = async move {
        let _ = rx.await;
    };
    let handle = gw.handle(post("/orders", Some("any"), r#"{"amount":1}"#), cancel);
    let driver = async {
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        let _ = tx.send(());
    };
    let (r, ()) = tokio::join!(handle, driver);
    assert_eq!(r.status, 499, "{}", text(&r));
    assert!(
        dropped.load(Ordering::SeqCst),
        "the authenticator await must be dropped"
    );
}

// ── Request scope ───────────────────────────────────────────────────────

#[tokio::test]
async fn the_request_scope_reaches_the_upstream_through_the_exchange() {
    let (gw, rec) = gateway();
    let mut req = post("/orders", Some("writer-token"), r#"{"amount":5}"#);
    req.scope = Some(42);
    let r = serve(&gw, req).await;
    assert_eq!(r.status, 200, "{}", text(&r));
    assert_eq!(rec.calls.lock().unwrap()[0].scope, Some(42));
    // A client cannot choose its scope: only the gateway sets the property.
    let mut sneaky = post("/orders", Some("writer-token"), r#"{"amount":5}"#);
    sneaky
        .headers
        .push(("CamelCfRequestScope".into(), "7".into()));
    serve(&gw, sneaky).await;
    assert_eq!(rec.calls.lock().unwrap()[1].scope, None);
}

// ── Instance-local state is an explicit, narrow opt-in ───────────────────

#[test]
fn the_worker_profile_does_not_accept_instance_state_by_default() {
    let yaml = r#"
routes:
  - id: limited
    from: "http://worker/limited"
    steps:
      - throttle:
          max_requests: 2
          period_secs: 1
          strategy: delay
          steps:
            - set_body:
                value: ok
"#;
    match build_with(yaml, profile()).0 {
        Err(BuildError::Capability(e)) => assert!(e.violations.iter().any(|v| v.requirement
            == Requirement::Capability(Capability::InstanceLocalState)
            && v.kind == Unavailability::NotConfigured)),
        Err(other) => panic!("expected a capability error, got {other}"),
        Ok(_) => panic!("throttle must not build without accepting instance state"),
    }
    let accepting = camel_cf_spike::gateway::worker_profile_accepting_instance_state();
    assert!(build_with(yaml, accepting.clone()).0.is_ok());
    // ... and accepting it does not open the door to shared state.
    let shared = r#"
routes:
  - id: shared
    from: "http://worker/shared"
    steps:
      - aggregate:
          header: K
"#;
    match build_with(shared, accepting).0 {
        Err(BuildError::Capability(e)) => assert!(
            e.violations
                .iter()
                .any(|v| v.requirement == Requirement::Capability(Capability::SharedState))
        ),
        Err(other) => panic!("expected a capability error, got {other}"),
        Ok(_) => panic!("shared state must stay unavailable"),
    }
}

#[test]
fn closures_and_unclassified_steps_do_not_pass_the_worker_profile() {
    use camel_core::BuilderStep;
    let route = camel_core::RouteDefinition::new(
        "http://worker/closure",
        vec![BuilderStep::Processor(camel_api::OpaqueProcessor(
            camel_api::BoxProcessor::new(camel_api::IdentityProcessor),
        ))],
    )
    .with_route_id("closure");
    let err = camel_core::route_capability::validate_route_capabilities(&route, &profile())
        .expect_err("opaque processor is unknown to the Worker profile");
    assert!(
        err.violations
            .iter()
            .any(|v| matches!(v.requirement, Requirement::Unclassified(_)))
    );
}

// ── The native consumer's parameters and mapping ─────────────────────────

#[tokio::test]
async fn http_method_takes_a_comma_list_as_a_worker_extension() {
    let yaml = r#"
routes:
  - id: read
    from: "http://worker/r?httpMethod=GET,HEAD"
    steps:
      - set_body:
          value: read
  - id: write
    from: "http://worker/r?httpMethod=POST"
    steps:
      - set_body:
          value: write
"#;
    let (gw, _) = build_with(yaml, profile());
    let gw = gw.expect("native httpMethod routes build");
    for (method, want) in [("GET", "read"), ("HEAD", "read"), ("POST", "write")] {
        let r = serve(&gw, request(method, "/r")).await;
        assert_eq!((r.status, text(&r).as_str()), (200, want), "{method}");
    }
    let r = serve(&gw, request("DELETE", "/r")).await;
    assert_eq!(r.status, 405);
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "allow" && v == "GET, HEAD, POST"),
        "{:?}",
        r.headers
    );
}

#[test]
fn overlapping_method_lists_are_rejected_at_load() {
    let yaml = r#"
routes:
  - id: a
    from: "http://worker/r?httpMethod=GET,POST"
    steps:
      - set_body:
          value: a
  - id: b
    from: "http://worker/r?httpMethod=POST"
    steps:
      - set_body:
          value: b
"#;
    match build_with(yaml, profile()).0 {
        Err(BuildError::Route(e)) => assert!(e.to_string().contains("both serve"), "{e}"),
        Err(other) => panic!("expected a route error, got {other}"),
        Ok(_) => panic!("overlapping routes must not build"),
    }
}

fn route_error_for(from: &str) -> String {
    let yaml = format!(
        "routes:\n  - id: x\n    from: \"{from}\"\n    steps:\n      - set_body:\n          value: x\n"
    );
    match build_with(&yaml, profile()).0 {
        Err(BuildError::Route(e)) => e.to_string(),
        Err(other) => panic!("{from}: expected a route error, got {other}"),
        Ok(_) => panic!("{from}: must not build"),
    }
}

/// A method parameter that names no method must not read as "any method".
#[test]
fn empty_methods_and_path_templates_are_rejected_at_load() {
    for from in [
        "http://worker/x?httpMethod=",
        "http://worker/x?httpMethod=,",
        "http://worker/x?httpMethod=GET,,POST",
        "http://worker/x?httpMethodRestrict=%20",
    ] {
        let e = route_error_for(from);
        assert!(e.contains("empty method"), "{from}: {e}");
    }
    let e = route_error_for("http://worker/orders/{id}");
    assert!(e.contains("path templates"), "{e}");
}

/// Methods are case-insensitive and a repeated method is one method.
#[tokio::test]
async fn methods_are_normalised_and_deduplicated() {
    let yaml = r#"
routes:
  - id: m
    from: "http://worker/m?httpMethod=get,GET,Head"
    steps:
      - set_body:
          value: ok
"#;
    let gw = build_with(yaml, profile()).0.expect("builds");
    for method in ["GET", "HEAD"] {
        assert_eq!(
            serve(&gw, request(method, "/m")).await.status,
            200,
            "{method}"
        );
    }
    let r = serve(&gw, request("POST", "/m")).await;
    assert_eq!(r.status, 405);
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k == "allow" && v == "GET, HEAD"),
        "{:?}",
        r.headers
    );
}

/// The route's `HttpErrorMapping` is applied by the gateway itself. Rest
/// lowering is the only authoring path that sets one, so the route comes from
/// a `rest:` block.
#[tokio::test]
async fn a_routes_http_error_mapping_applies_to_business_errors() {
    let yaml = r#"
rest:
  - host: worker
    port: 80
    path: /api
    error_mapping:
      kinds:
        custom-kind: 418
    operations:
      - method: GET
        path: /mapped
        operation_id: mapped
        binding: raw
        consumes: "*/*"
        produces: text/plain
        steps:
          - throw:
              code: TEAPOT
              kind: custom-kind
      - method: GET
        path: /unmapped
        operation_id: unmapped
        binding: raw
        consumes: "*/*"
        produces: text/plain
        steps:
          - throw:
              code: TEAPOT
              kind: other-kind
"#;
    let (gw, _) = build_with(yaml, profile());
    let gw = gw.expect("rest routes build under the worker profile");
    let r = serve(&gw, request("GET", "/api/mapped")).await;
    assert_eq!(r.status, 418, "{}", text(&r));
    assert_eq!(text(&r), r#"{"error":"TEAPOT","kind":"custom-kind"}"#);
    // The table maps only `custom-kind`; any other kind falls back to the
    // shared default map, whose answer for an unknown kind is 500.
    assert_eq!(
        serve(&gw, request("GET", "/api/unmapped")).await.status,
        500
    );
}

#[test]
fn the_worker_profile_allows_http_ingress_but_not_http_egress() {
    let yaml = r#"
routes:
  - id: ssrf
    from: "http://worker/s"
    steps:
      - to: "http://169.254.169.254/"
"#;
    match build_with(yaml, profile()).0 {
        Err(BuildError::Capability(e)) => {
            let comps: Vec<_> = e
                .violations
                .iter()
                .filter(|v| matches!(v.requirement, Requirement::Component(_)))
                .map(|v| v.location.as_str())
                .collect();
            assert_eq!(comps, ["steps[0].to"], "ingress allowed, egress not");
        }
        Err(other) => panic!("expected a capability error, got {other}"),
        Ok(_) => panic!("http egress must not build"),
    }
}
