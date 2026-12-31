use super::*;

// ── wrapped security classification tests ──

const WRAPPED_HTTP_URI: &str = "master:lock:http://127.0.0.1:0/x";

fn assert_wrapped_error(err: CamelError, route_id: &str, fragment: &str) {
    let msg = match err {
        CamelError::RouteError(msg) => msg,
        other => panic!("expected RouteError, got: {other}"),
    };
    assert!(
        msg.contains(route_id),
        "error must name route '{route_id}': {msg}"
    );
    assert!(
        msg.contains(fragment),
        "error must contain '{fragment}': {msg}"
    );
}

#[test]
fn wrapped_http_authenticated_only_compiles_authenticated_plan() {
    let def = RouteDefinition::new(WRAPPED_HTTP_URI, vec![])
        .with_route_id("wrapped-auth")
        .with_security_authenticator(Arc::new(StubAuth))
        .with_provider_registry(Arc::new(providers(1, None)));
    let plan = super::compile_route_security_plan(&def, &providers(1, None))
        .expect("compilation must succeed")
        .expect("wrapped authenticated route must get a plan");
    assert!(matches!(plan.access_mode, AccessMode::Authenticated));
    assert_eq!(plan.provider_ref, Some("idp-a".to_string()));
    assert_eq!(plan.transport, TransportId::Http);
    assert_eq!(
        plan.credential_sources,
        vec![CredentialSource::AuthorizationHeader]
    );
}

#[test]
fn wrapped_http_provider_only_compiles_authenticated_plan() {
    let def = RouteDefinition::new(WRAPPED_HTTP_URI, vec![])
        .with_route_id("wrapped-provider")
        .with_security_provider("idp-a")
        .with_provider_registry(Arc::new(providers(1, None)));
    let plan = super::compile_route_security_plan(&def, &providers(1, None))
        .expect("compilation must succeed")
        .expect("wrapped provider-only route must get a plan");
    assert!(matches!(plan.access_mode, AccessMode::Authenticated));
    assert_eq!(plan.provider_ref, Some("idp-a".to_string()));
    assert_eq!(plan.transport, TransportId::Http);
}

#[test]
fn wrapped_http_policy_compiles_authorized_plan() {
    let def = RouteDefinition::new(WRAPPED_HTTP_URI, vec![])
        .with_route_id("wrapped-policy")
        .with_security_policy(allow_policy_config())
        .with_provider_registry(Arc::new(providers(1, None)));
    let plan = super::compile_route_security_plan(&def, &providers(1, None))
        .expect("compilation must succeed")
        .expect("wrapped policy route must get a plan");
    assert!(matches!(plan.access_mode, AccessMode::Authorized(_)));
    assert_eq!(plan.provider_ref, Some("idp-a".to_string()));
    assert_eq!(plan.transport, TransportId::Http);
}

#[test]
fn wrapped_http_no_security_compiles_public_http_plan() {
    let def = RouteDefinition::new(WRAPPED_HTTP_URI, vec![]).with_route_id("wrapped-public");
    let plan = compile_route_security_plan(&def, &providers(1, None))
        .expect("compilation must succeed")
        .expect("wrapped http route without security must get a plan");
    assert!(matches!(plan.access_mode, AccessMode::Public));
    assert_eq!(plan.provider_ref, None);
    assert_eq!(plan.transport, TransportId::Http);
}

#[test]
fn wrapped_non_server_compiles_no_plan() {
    let def = RouteDefinition::new("master:lock:timer:tick?period=1000", vec![])
        .with_route_id("wrapped-timer");
    let plan =
        compile_route_security_plan(&def, &providers(1, None)).expect("compilation must succeed");
    assert!(plan.is_none(), "wrapped non-server must compile no plan");
}

#[test]
fn over_depth_wrapper_chain_rejected() {
    let mut uri = String::from("http://127.0.0.1:0/x");
    for _ in 0..MAX_WRAPPER_DEPTH + 1 {
        uri = format!("master:lock:{uri}");
    }
    let def = RouteDefinition::new(uri, vec![]).with_route_id("wrapped-deep");
    let err = compile_route_security_plan(&def, &providers(1, None))
        .expect_err("over-depth wrapper chain must be rejected");
    let msg = err.to_string();
    assert!(msg.contains("wrapped-deep"), "got: {msg}");
}

#[test]
fn wrapped_grpc_cookie_credential_source_rejected() {
    let def = RouteDefinition::new("master:lock:grpc://127.0.0.1:9090/svc", vec![])
        .with_route_id("wrapped-grpc-cookie")
        .with_security_policy(
            SecurityPolicyConfig::new(AllowPolicy)
                .with_credential_sources(vec![CredentialSource::Cookie { name: "sid".into() }]),
        )
        .with_provider_registry(Arc::new(providers(1, None)));
    let err = super::compile_route_security_plan(&def, &providers(1, None))
        .expect_err("wrapped grpc route with Cookie source must be rejected");
    let msg = match err {
        CamelError::RouteError(msg) => msg,
        other => panic!("expected RouteError, got: {other}"),
    };
    assert!(msg.contains("wrapped-grpc-cookie"), "got: {msg}");
    assert!(
        msg.contains("credential source Cookie is not supported on grpc transport"),
        "got: {msg}"
    );
}

#[test]
fn wrapped_ws_policy_transport_is_ws() {
    assert_eq!(
        super::transport_from_uri("master:lock:ws://127.0.0.1:8080/x"),
        TransportId::Ws
    );
    assert_eq!(
        super::transport_from_uri("master:lock:wss://127.0.0.1:8443/x"),
        TransportId::Ws
    );

    let def = RouteDefinition::new("master:lock:ws://127.0.0.1:8080/x", vec![])
        .with_route_id("wrapped-ws")
        .with_security_policy(allow_policy_config())
        .with_provider_registry(Arc::new(providers(1, None)));
    let plan = super::compile_route_security_plan(&def, &providers(1, None))
        .expect("compilation must succeed")
        .expect("wrapped ws route must get a plan");
    assert!(matches!(plan.access_mode, AccessMode::Authorized(_)));
    assert_eq!(plan.transport, TransportId::Ws);
}

#[test]
fn wrapped_non_server_security_rejected_naming_route() {
    let policy_def = RouteDefinition::new("master:lock:timer:tick?period=1000", vec![])
        .with_route_id("wrapped-timer-policy")
        .with_security_policy(allow_policy_config())
        .with_provider_registry(Arc::new(providers(1, None)));
    let err = super::compile_route_security_plan(&policy_def, &providers(1, None))
        .expect_err("wrapped non-server route with policy must be rejected");
    assert_wrapped_error(
        err,
        "wrapped-timer-policy",
        WRAPPED_NON_SERVER_SECURITY_REJECTION,
    );

    let auth_def = RouteDefinition::new("master:lock:timer:tick?period=1000", vec![])
        .with_route_id("wrapped-timer-auth")
        .with_security_authenticator(Arc::new(StubAuth))
        .with_provider_registry(Arc::new(providers(1, None)));
    let err = super::compile_route_security_plan(&auth_def, &providers(1, None))
        .expect_err("wrapped non-server route with authenticator must be rejected");
    assert_wrapped_error(
        err,
        "wrapped-timer-auth",
        WRAPPED_NON_SERVER_SECURITY_REJECTION,
    );
}

#[test]
fn nested_wrapper_chain_rejected_naming_route() {
    let def = RouteDefinition::new("master:outer:master:inner:http://127.0.0.1:0/x", vec![])
        .with_route_id("wrapped-nested");
    let err = super::compile_route_security_plan(&def, &providers(1, None))
        .expect_err("nested wrapper chain must be rejected");
    assert_wrapped_error(err, "wrapped-nested", NESTED_WRAPPER_REJECTION);
}

#[test]
fn malformed_wrapper_rejected_naming_route() {
    for (index, uri) in ["master:", "master:lock", "master::http://127.0.0.1:0/x"]
        .into_iter()
        .enumerate()
    {
        // No security declaration: the malformed wrapper still fails closed
        // instead of classifying as a non-server consumer.
        let plain_id = format!("malformed-plain-{index}");
        let def = RouteDefinition::new(uri, vec![]).with_route_id(&plain_id);
        let err = super::compile_route_security_plan(&def, &providers(1, None))
            .expect_err("malformed wrapper must be rejected without a declaration");
        assert_wrapped_error(err, &plain_id, MALFORMED_WRAPPER_REJECTION);

        // Provider-only declaration: must not be discarded by the transport
        // lookup.
        let declared_id = format!("malformed-declared-{index}");
        let def = RouteDefinition::new(uri, vec![])
            .with_route_id(&declared_id)
            .with_security_provider("idp-a")
            .with_provider_registry(Arc::new(providers(1, None)));
        let err = super::compile_route_security_plan(&def, &providers(1, None))
            .expect_err("malformed wrapper must be rejected with a security declaration");
        assert_wrapped_error(err, &declared_id, MALFORMED_WRAPPER_REJECTION);
    }

    // Outer wrapper with a malformed inner `master:` delegate (no further
    // delegate layer to unwrap) is rejected as malformed, not classified as a
    // non-server consumer.
    let inner_malformed = RouteDefinition::new("master:outer:master:inner", vec![])
        .with_route_id("malformed-inner-plain");
    let err = super::compile_route_security_plan(&inner_malformed, &providers(1, None))
        .expect_err("malformed inner wrapper must be rejected without a declaration");
    assert_wrapped_error(err, "malformed-inner-plain", MALFORMED_WRAPPER_REJECTION);
}

struct ParityShape {
    name: &'static str,
    route_id: &'static str,
    fragment: &'static str,
    /// Build a fresh definition per call: `RouteDefinition` is not `Clone`.
    build: fn(&str) -> RouteDefinition,
}

fn build_nested_wrapper_shape(route_id: &str) -> RouteDefinition {
    RouteDefinition::new("master:outer:master:inner:http://127.0.0.1:0/x", vec![])
        .with_route_id(route_id)
}

fn build_over_depth_wrapper_shape(route_id: &str) -> RouteDefinition {
    let mut uri = String::from("http://127.0.0.1:0/x");
    for _ in 0..MAX_WRAPPER_DEPTH + 1 {
        uri = format!("master:lock:{uri}");
    }
    RouteDefinition::new(uri, vec![]).with_route_id(route_id)
}

fn build_secured_non_server_wrapper_shape(route_id: &str) -> RouteDefinition {
    RouteDefinition::new("master:lock:timer:tick?period=1000", vec![])
        .with_route_id(route_id)
        .with_security_policy(allow_policy_config())
        .with_provider_registry(Arc::new(providers(1, None)))
}

fn build_malformed_wrapper_shape(route_id: &str) -> RouteDefinition {
    RouteDefinition::new("master:lock", vec![])
        .with_route_id(route_id)
        .with_security_provider("idp-a")
        .with_provider_registry(Arc::new(providers(1, None)))
}

fn build_malformed_inner_wrapper_shape(route_id: &str) -> RouteDefinition {
    RouteDefinition::new("master:outer:master:inner", vec![]).with_route_id(route_id)
}

const REJECTED_PARITY_SHAPES: [ParityShape; 5] = [
    ParityShape {
        name: "nested wrapper chain",
        route_id: "parity-nested",
        fragment: NESTED_WRAPPER_REJECTION,
        build: build_nested_wrapper_shape,
    },
    ParityShape {
        name: "over-depth wrapper chain",
        route_id: "parity-depth",
        fragment: "maximum wrapper depth",
        build: build_over_depth_wrapper_shape,
    },
    ParityShape {
        name: "secured non-server wrapper",
        route_id: "parity-nonserver",
        fragment: WRAPPED_NON_SERVER_SECURITY_REJECTION,
        build: build_secured_non_server_wrapper_shape,
    },
    ParityShape {
        name: "malformed wrapper",
        route_id: "parity-malformed",
        fragment: MALFORMED_WRAPPER_REJECTION,
        build: build_malformed_wrapper_shape,
    },
    ParityShape {
        name: "malformed inner wrapper",
        route_id: "parity-malformed-inner",
        fragment: MALFORMED_WRAPPER_REJECTION,
        build: build_malformed_inner_wrapper_shape,
    },
];

#[tokio::test]
async fn rejected_wrapped_shapes_parity_across_entry_points() {
    for shape in REJECTED_PARITY_SHAPES {
        let def = (shape.build)(shape.route_id);
        let err =
            super::compile_route_security_plan(&def, &providers(1, None)).expect_err(&format!(
                "{}: rejected wrapper shape must fail plan compilation",
                shape.name
            ));
        assert_wrapped_error(err, shape.route_id, shape.fragment);

        let (mut controller, _log) = recording_controller(&["master"]);
        let err = controller
            .compile_route_definition((shape.build)(shape.route_id))
            .expect_err(&format!(
                "{}: rejected wrapper shape must fail compile_route_definition",
                shape.name
            ));
        assert_wrapped_error(err, shape.route_id, shape.fragment);

        let err = controller
            .compile_route_definition_with_generation((shape.build)(shape.route_id), 1)
            .expect_err(&format!(
                "{}: rejected wrapper shape must fail compile_route_definition_with_generation",
                shape.name
            ));
        assert_wrapped_error(err, shape.route_id, shape.fragment);

        let err = controller
            .add_route((shape.build)(shape.route_id))
            .await
            .expect_err(&format!(
                "{}: rejected wrapper shape must fail managed staging",
                shape.name
            ));
        assert_wrapped_error(err, shape.route_id, shape.fragment);
    }
}

// ── wrapped security embedding, staging, and start tests ──

fn recording_controller(
    schemes: &[&'static str],
) -> (
    crate::lifecycle::adapters::route_controller::DefaultRouteController,
    Arc<Mutex<Vec<String>>>,
) {
    use crate::lifecycle::adapters::route_controller::DefaultRouteController;
    use crate::shared::components::domain::Registry;

    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let component_registry = Arc::new(std::sync::Mutex::new(Registry::new()));
    {
        let mut guard = component_registry.lock().expect("registry lock");
        for scheme in schemes.iter().copied() {
            guard.register(Arc::new(RecordingComponent {
                scheme,
                log: Arc::clone(&log),
            }));
        }
    }

    let controller = DefaultRouteController::new(
        component_registry,
        Arc::new(camel_api::NoopPlatformService::default()),
    );
    (controller, log)
}

fn wrapped_embed_def() -> RouteDefinition {
    RouteDefinition::new(WRAPPED_HTTP_URI, vec![])
        .with_route_id("wrapped-embed")
        .with_security_authenticator(Arc::new(StubAuth))
        .with_security_provider("idp-a")
        .with_provider_registry(Arc::new(providers(1, None)))
}

#[tokio::test]
async fn embedding_compile_accepts_wrapped_http_security() {
    use tower::ServiceExt;

    let (controller, _log) = recording_controller(&["master"]);

    let pipeline_a = controller
        .compile_route_definition(wrapped_embed_def())
        .expect("compile_route_definition must accept wrapped http security");
    let pipeline_b = controller
        .compile_route_definition_with_generation(wrapped_embed_def(), 1)
        .expect("compile_route_definition_with_generation must accept wrapped http security");

    for (api, pipeline) in [
        ("compile_route_definition", pipeline_a),
        ("compile_route_definition_with_generation", pipeline_b),
    ] {
        let result = pipeline.oneshot(Exchange::default()).await;
        match result {
            Err(CamelError::Unauthenticated(_)) => { /* expected denial */ }
            Err(other) => {
                panic!("{api}: expected Unauthenticated denial, got a different error: {other}")
            }
            Ok(_) => panic!("{api}: a carrier-less exchange must be denied"),
        }
    }
}

enum ExpectedWrappedAccess {
    Authenticated,
    Authorized,
}

impl ExpectedWrappedAccess {
    fn assert_plan(&self, plan: &RouteSecurityPlan) {
        match self {
            Self::Authenticated => assert!(
                matches!(plan.access_mode, AccessMode::Authenticated),
                "expected Authenticated plan, got {:?}",
                plan.access_mode
            ),
            Self::Authorized => assert!(
                matches!(plan.access_mode, AccessMode::Authorized(_)),
                "expected Authorized plan, got {:?}",
                plan.access_mode
            ),
        }
    }
}

async fn assert_wrapped_http_staging(
    def: RouteDefinition,
    route_id: &str,
    expected_access: ExpectedWrappedAccess,
    expected_provider_ref: Option<&str>,
    expected_sources: &[CredentialSource],
) {
    let (mut controller, log) = recording_controller(&["master"]);
    controller
        .add_route(def)
        .await
        .unwrap_or_else(|e| panic!("wrapped http {route_id} staging must succeed: {e}"));
    let managed = controller
        .routes
        .get(route_id)
        .unwrap_or_else(|| panic!("route '{route_id}' must be registered after staging"));
    let plan = managed
        .compiled
        .security_plan
        .as_ref()
        .unwrap_or_else(|| panic!("wrapped route '{route_id}' must hold a compiled plan"));
    expected_access.assert_plan(plan);
    assert_eq!(plan.transport, TransportId::Http);
    assert_eq!(plan.provider_ref.as_deref(), expected_provider_ref);
    assert_eq!(plan.credential_sources.as_slice(), expected_sources);

    controller
        .start_route(route_id)
        .await
        .unwrap_or_else(|e| panic!("wrapped http {route_id} route must start: {e}"));
    let recorded = log.lock().expect("recorder log").clone();
    let plan_pos = recorded
        .iter()
        .position(|e| e == "plan:master:http")
        .unwrap_or_else(|| panic!("missing 'plan:master:http' in {recorded:?}"));
    let start_pos = recorded
        .iter()
        .position(|e| e == "start:master")
        .unwrap_or_else(|| panic!("missing 'start:master' in {recorded:?}"));
    assert!(
        plan_pos < start_pos,
        "plan attach must precede consumer start: {recorded:?}"
    );

    controller
        .stop_route(route_id)
        .await
        .expect("stop must succeed");
}

#[tokio::test]
async fn staging_accepts_wrapped_http_authenticated() {
    // Socket-free: the stub `master` component never binds sockets;
    // `127.0.0.1:18080` is a bind-key string only, never bound.
    let def = RouteDefinition::new("master:lock:http://127.0.0.1:18080/x", vec![])
        .with_route_id("wrapped-auth-stage")
        .with_security_authenticator(Arc::new(StubAuth))
        .with_provider_registry(Arc::new(providers(1, None)));
    assert_wrapped_http_staging(
        def,
        "wrapped-auth-stage",
        ExpectedWrappedAccess::Authenticated,
        Some("idp-a"),
        &[CredentialSource::AuthorizationHeader],
    )
    .await;
}

#[tokio::test]
async fn staging_accepts_wrapped_http_provider_only() {
    // Socket-free: the stub `master` component never binds sockets;
    // `127.0.0.1:18080` is a bind-key string only, never bound.
    let def = RouteDefinition::new("master:lock:http://127.0.0.1:18080/x", vec![])
        .with_route_id("wrapped-provider-stage")
        .with_security_provider("idp-a")
        .with_provider_registry(Arc::new(providers(1, None)));
    assert_wrapped_http_staging(
        def,
        "wrapped-provider-stage",
        ExpectedWrappedAccess::Authenticated,
        Some("idp-a"),
        &[CredentialSource::AuthorizationHeader],
    )
    .await;
}

#[tokio::test]
async fn staging_accepts_wrapped_http_policy() {
    // Socket-free: the stub `master` component never binds sockets;
    // `127.0.0.1:18080` is a bind-key string only, never bound.
    let def = RouteDefinition::new("master:lock:http://127.0.0.1:18080/x", vec![])
        .with_route_id("wrapped-policy-stage")
        .with_security_policy(allow_policy_config())
        .with_provider_registry(Arc::new(providers(1, None)));
    assert_wrapped_http_staging(
        def,
        "wrapped-policy-stage",
        ExpectedWrappedAccess::Authorized,
        Some("idp-a"),
        &[CredentialSource::AuthorizationHeader],
    )
    .await;
}

#[tokio::test]
async fn start_wrapped_public_nonloopback_rejected_by_exposure_gate() {
    // Socket-free: the stub `master` component never binds sockets;
    // `0.0.0.0:18099` is a bind-key string only, never bound.
    let (mut controller, _log) = recording_controller(&["master"]);
    controller
        .add_route(
            RouteDefinition::new("master:lock:http://0.0.0.0:18099/x", vec![])
                .with_route_id("wrapped-gate"),
        )
        .await
        .expect("wrapped public route stages");
    let err = controller
        .start_route("wrapped-gate")
        .await
        .expect_err("non-loopback wrapped public route must be refused by the gate");
    let msg = err.to_string();
    assert!(msg.contains("0.0.0.0:18099"), "got: {msg}");
    assert!(msg.contains("wrapped-gate"), "got: {msg}");
}

#[tokio::test]
async fn start_wrapped_and_unwrapped_public_siblings_both_named_by_gate() {
    // Socket-free: the stub `master` and `http` components never bind sockets;
    // `0.0.0.0:18099` is a bind-key string only, never bound.
    let (mut controller, _log) = recording_controller(&["master", "http"]);
    controller
        .add_route(
            RouteDefinition::new("http://0.0.0.0:18099/a", vec![]).with_route_id("sibling-plain"),
        )
        .await
        .expect("unwrapped public sibling stages");
    controller
        .add_route(
            RouteDefinition::new("master:lock:http://0.0.0.0:18099/b", vec![])
                .with_route_id("sibling-wrapped"),
        )
        .await
        .expect("wrapped public sibling stages");
    let err = controller
        .start_route("sibling-wrapped")
        .await
        .expect_err("non-loopback public siblings must be refused by the gate");
    let msg = err.to_string();
    assert!(msg.contains("0.0.0.0:18099"), "got: {msg}");
    assert!(msg.contains("sibling-plain"), "got: {msg}");
    assert!(msg.contains("sibling-wrapped"), "got: {msg}");
}

#[tokio::test]
async fn start_wrapped_loopback_public_starts() {
    // Socket-free: the stub `master` component never binds sockets;
    // `127.0.0.1:18080` is a bind-key string only, never bound.
    let (mut controller, _log) = recording_controller(&["master"]);
    controller
        .add_route(
            RouteDefinition::new("master:lock:http://127.0.0.1:18080/x", vec![])
                .with_route_id("wrapped-loopback"),
        )
        .await
        .expect("wrapped loopback public route stages");
    controller
        .start_route("wrapped-loopback")
        .await
        .expect("wrapped loopback public route starts");
    controller
        .stop_route("wrapped-loopback")
        .await
        .expect("stop must succeed");
}

#[tokio::test]
async fn start_wrapped_public_nonloopback_acknowledged_starts() {
    // Socket-free: the stub `master` component never binds sockets;
    // `0.0.0.0:18099` is a bind-key string only, never bound.
    use crate::lifecycle::adapters::route_controller_trait::BindExposureAcks;

    let (mut controller, _log) = recording_controller(&["master"]);
    controller.set_bind_exposure_acks(BindExposureAcks::new(std::collections::HashMap::from([(
        "0.0.0.0:18099".to_string(),
        true,
    )])));
    controller
        .add_route(
            RouteDefinition::new("master:lock:http://0.0.0.0:18099/x", vec![])
                .with_route_id("wrapped-acked"),
        )
        .await
        .expect("acknowledged wrapped public route stages");
    controller
        .start_route("wrapped-acked")
        .await
        .expect("acknowledged wrapped public route starts");
    controller
        .stop_route("wrapped-acked")
        .await
        .expect("stop must succeed");
}
