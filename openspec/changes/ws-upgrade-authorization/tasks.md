# Tasks: ws-upgrade-authorization

Single delivery phase (design.md has no `## Phases` section: one coherent
slice — restore upgrade-time authorization + binding-consistency proof +
docs/spec alignment). Tests are authored and demonstrated at baseline
(`8ed0be3e8`) BEFORE any implementation task. The stubs and harness below
reference only existing project symbols; no new production symbol is
introduced.

**Spec coverage map** (blessed deltas under `openspec/changes/ws-upgrade-authorization/specs/`):

- `security-kernel` ADDED "WebSocket upgrade authorization":
  - valid token lacking required role is rejected at upgrade → Task 1.1 `ws_authorized_role_missing_rejected_403_no_broadcast`
  - valid token with the required role upgrades → Task 1.1 `ws_authorized_role_present_upgrades_and_receives_broadcast`
  - role-rejected connection never receives a broadcast → Task 1.1 `ws_authorized_role_missing_rejected_403_no_broadcast`
  - Authenticated plan performs no policy evaluation at upgrade → Task 1.1 `ws_authenticated_plan_without_roles_still_upgrades`
  - request-dependent policy denies on the admission Exchange → Task 1.2 `ws_authorized_request_dependent_policy_denies_403`
  - admission Exchange is a frame-Exchange subset → Task 1.2 `ws_authorized_request_dependent_policy_denies_403`
  - provider unavailability during policy evaluation maps to 503 → Task 1.2 `ws_authorized_policy_provider_unavailable_maps_503`
- `security-kernel` MODIFIED "Typed auth-provider unavailability propagation":
  - Typed mapping at the kernel boundary → unchanged existing camel-auth tests (Task 2.1 acceptance runs `cargo test -p camel-auth`)
  - WebSocket denial maps to 503 by variant → Task 1.2 `ws_authorized_policy_provider_unavailable_maps_503` + existing `ws_upgrade_error_provider_unavailable_is_503` (Task 2.1 acceptance)
  - WebSocket denial maps to 403 by variant → Task 1.3 `ws_upgrade_error_unauthorized_is_403` (passes after Task 2.1)
  - gRPC denial maps to UNAVAILABLE by variant → unchanged existing camel-component-grpc tests (no gRPC file changed; `cargo test -p camel-component-grpc` runs in the STAGE 4 lane sweep)
  - Wording independence → existing `ws_upgrade_error_provider_unavailable_is_503` + Task 1.2 `ws_authorized_policy_provider_unavailable_maps_503` (arbitrary detail string)
  - Error-handler catch compatibility → unchanged existing camel-api tests (Task 2.1 acceptance runs `cargo test -p camel-api`)
  - Other processor errors keep the internal status → existing `ws_upgrade_error_generic_processor_error_is_500` (Task 2.1 acceptance)
- `security` MODIFIED "Route-declared credential sources": the two NEW
  scenarios "uncarryable source on WS rejected at load" and "uncarryable
  source on MCP rejected at load" are backed by existing tests
  `compilation_rejects_queryparam_on_mcp_and_ws` (covers ws + mcp) and
  `compilation_rejects_cookie_on_grpc` (crates/camel-core/src/lifecycle/adapters/route_compiler_ext_tests.rs);
  the ten carried-over canonical scenarios ("default is header-only when key
  absent", "absent key rejects cookie-transported token", "malformed source
  form rejected at load", "empty list and empty names rejected at load",
  "invalid custom-header name rejected at load", "sources on
  non-authenticating policy variant rejected at load", "custom header source
  authenticates API key", "gRPC honors declared custom-header source", "gRPC
  default remains authorization bearer", "uncarryable source on gRPC rejected
  at load") are unchanged from the canonical spec text and keep their
  existing camel-core / camel-auth owning suites (no edit by this change;
  STAGE 4 runs `cargo test --workspace --lib`). Task 3.1 updates the operator
  docs to match and its acceptance re-runs the two named tests.
- `ws-component` ADDED "Server-mode upgrade authorization order":
  - origin rejection precedes authentication → Task 1.1 `ws_origin_rejected_before_authentication_and_policy`
  - missing or invalid credential is rejected before authorization → Task 1.1 `ws_authorized_missing_credential_rejected_401_no_policy_eval`
  - provider unavailability is rejected before authorization → Task 1.1 `ws_authorized_authenticate_unavailable_maps_503_no_policy_eval`
  - authorization denial precedes the upgrade → Task 1.1 `ws_authorized_role_missing_rejected_403_no_broadcast` + Task 1.2 `ws_authorized_request_dependent_policy_denies_403`
  - admitted client reaches the 101 upgrade → Task 1.1 `ws_authorized_role_present_upgrades_and_receives_broadcast`
  - server push reaches admitted connections only → Task 1.1 `ws_authorized_mixed_clients_broadcast_reaches_admitted_only`
- `ws-component` ADDED "Server-mode admission state consistency":
  - start publishes the plan before the dispatch entry → Task 2.2 (single dispatch write guard in `finish_start`, acceptance check)
  - stop removes the dispatch entry before the plan → Task 2.2 (single dispatch write guard in `stop`, acceptance check)
  - binding snapshot never observes a mixed binding → Task 2.2 (single dispatch write guard) + Task 1.3 `ws_stale_upgrade_does_not_register_into_replacement_binding`
  - stale upgrade does not enter a replacement binding → Task 1.3 `ws_stale_upgrade_does_not_register_into_replacement_binding` (passes after Task 2.2)

## camel-component-ws tests

### Task 1.1: Integration harness + T1-T4 + origin/authn-order guard tests

**Files:**
- `crates/components/camel-ws/tests/ws_upgrade_authorization_test.rs` (new)

**Steps:**
1. Create the file with the workspace imports that THIS task uses: `std::sync::Arc`,
   `std::sync::atomic::{AtomicUsize, Ordering}`, `std::time::Duration`,
   `async_trait::async_trait`, `camel_api::CamelError`,
   `camel_api::security_policy::{AccessMode, AuthContext, AuthorizationDecision, Principal, RouteSecurityPlan, SecurityPolicy, TransportId}`,
   `camel_auth::{CredentialSource, ProviderEntry, ProviderRegistry, RolePolicy, StaticTokenAuthenticator, TokenAuthenticator}`,
   `camel_auth::native_auth::{NativeCredential, NativeCredentialSecret, NativeCredentialStore}`,
   `camel_component_api::{Body as CamelBody, Component, Consumer, ConsumerContext, Endpoint, Exchange, ExchangeEnvelope, Message as CamelMessage, NoOpComponentContext, ProducerContext, SecurityContext}`,
   `camel_component_api::test_support::NoopRuntimeObservability`,
   `camel_component_ws::{ServerRegistry, WsComponent, WsConnectionRegistry, WsConsumer, WsEndpointConfig}`,
   `futures::StreamExt`, `tokio::sync::mpsc`,
   `tokio_tungstenite::MaybeTlsStream`,
   `tokio_tungstenite::tungstenite::ClientRequestBuilder`,
   `tokio_tungstenite::tungstenite::Error as WsError`,
   `tokio_tungstenite::tungstenite::protocol::Message as ClientMessage`,
   `tower::ServiceExt`. (Task 1.2 adds `std::collections::HashMap`, `std::collections::HashSet`,
   `std::sync::Mutex`, `camel_api::AuthPrincipal`, and `camel_auth::read_carrier`;
   Task 1.3 adds `std::sync::atomic::AtomicBool`, `axum::Router`,
   `axum::extract::ws::Message as ServerWsMessage`, `tokio::sync::RwLock`,
   `camel_component_ws::{WsAppState, WsPathConfig, dispatch_handler}`.)
2. Add constants: `PATH = "/ws/authz"`, `PROVIDER = "idp-ws-authz"`,
   `TOKEN_NO_ROLE = "SENTINEL_AUTHZ_NOROLE"`,
   `TOKEN_ROLE = "SENTINEL_AUTHZ_OTRO"`, `SUBJECT = "svc-authz"`,
   `ROUTE_ID = "ws-authz-test-route"`.
3. Add fixture functions:
   - `fn principal_with_roles(roles: Vec<&str>) -> Principal` (subject `SUBJECT`, issuer `"ws-authz-test"`, empty audience/scopes, `claims: serde_json::Value::Null`).
   - `fn provider_registry() -> Arc<ProviderRegistry>`: `NativeCredentialStore::try_new` with TWO credentials (secret `TOKEN_NO_ROLE` → `principal_with_roles(vec![])`; secret `TOKEN_ROLE` → `principal_with_roles(vec!["otro"])`), registered under `PROVIDER` as `ProviderEntry { authenticator: Arc::new(StaticTokenAuthenticator::new(store)), audience_binding: None }` in a `ProviderRegistry::new()` (no `authn_cache`). Return `Arc::new(registry)`.
   - `fn cookie_sources() -> Vec<CredentialSource>` = `vec![CredentialSource::Cookie { name: "session".into() }]`.
   - `fn authorized_role_plan() -> RouteSecurityPlan`: `AccessMode::Authorized(Arc::new(RolePolicy::new(vec!["otro".into()], true)))`, `provider_ref: Some(PROVIDER.into())`, `transport: TransportId::Ws`, `credential_sources: cookie_sources()`, `audience_binding: None`.
   - `fn authorized_counting_plan(calls: Arc<AtomicUsize>) -> RouteSecurityPlan`: same shape with `AccessMode::Authorized(Arc::new(CountingPolicy { calls }))` — the counting policy lives in the PLAN's `Authorized` mode where upgrade evaluation reads it, not only in `SecurityContext::from_arc`.
   - `fn authorized_plan_with(policy: Arc<dyn SecurityPolicy>) -> RouteSecurityPlan`: same shape as `authorized_role_plan` with `AccessMode::Authorized(policy)`.
   - `fn plan_only_sec_ctx(plan: RouteSecurityPlan, providers: Arc<ProviderRegistry>) -> SecurityContext`: `SecurityContext::from_plan(plan).with_providers(providers)` (NO context policy field — proves the compiled plan's policy is the only policy source).
   - `fn authenticated_plan() -> RouteSecurityPlan`: `AccessMode::Authenticated`, `provider_ref: Some(PROVIDER.into())`, `transport: TransportId::Ws`, `credential_sources: cookie_sources()`, `audience_binding: None`.
   - `fn sec_ctx(plan: RouteSecurityPlan, providers: Arc<ProviderRegistry>, policy: Arc<dyn SecurityPolicy>) -> SecurityContext`: `SecurityContext::from_arc(policy).with_plan(plan).with_providers(providers)`.
   - `struct CountingPolicy { calls: Arc<AtomicUsize> }` implementing `SecurityPolicy`: `evaluate` increments `calls` and returns `Ok(AuthorizationDecision::Granted { principal: principal_with_roles(vec!["otro"]) })`.
   - `struct CountingProvider { calls: Arc<AtomicUsize>, principal: Principal }` implementing `TokenAuthenticator`: `authenticate_bearer` increments `calls` and returns `Ok(self.principal.clone())`.
   - `struct UnavailableProvider` implementing `TokenAuthenticator`: `authenticate_bearer` returns `Err(CamelError::AuthProviderUnavailable("fixture: idp unreachable".into()))`.
4. Add the real consumer + producer harness:
   - `type ClientStream = tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;`
   - `struct Harness { uri: String, consumer: WsConsumer, path_registry: Arc<WsConnectionRegistry>, _route_rx: mpsc::Receiver<ExchangeEnvelope>, _server_registry: Arc<ServerRegistry> }`.
   - `async fn start_harness_with(mutate: impl FnOnce(&mut WsEndpointConfig), ctx: SecurityContext) -> Harness`: bind `tokio::net::TcpListener::bind("127.0.0.1:0")`; `let port = listener.local_addr().unwrap().port();`; `let uri = format!("ws://127.0.0.1:{port}{PATH}");`; `let mut ep_cfg = WsEndpointConfig::from_uri(&uri).unwrap(); mutate(&mut ep_cfg);`; `let server_registry = Arc::new(ServerRegistry::new());`; `let mut consumer = WsConsumer::with_server_registry(ep_cfg.server_config(), Arc::new(NoopRuntimeObservability), Arc::clone(&server_registry));`; `consumer.set_security_context(ctx);`; `let (route_tx, route_rx) = mpsc::channel(16);`; `let cctx = ConsumerContext::new(route_tx, tokio_util::sync::CancellationToken::new(), ROUTE_ID.to_string());`; `consumer.start_with_listener(cctx, listener).await.unwrap();`; `let (state, _h, _c) = server_registry.get_or_spawn("127.0.0.1", port, None, Arc::new(NoopRuntimeObservability), ROUTE_ID.to_string()).await.unwrap();`; `let path_registry = state.registries.get(PATH).map(|e| Arc::clone(e.value())).expect("path registry published")`; return the Harness (`port` stays a local).
   - `async fn start_harness(ctx: SecurityContext) -> Harness`: calls `start_harness_with(|_| {}, ctx)`.
   - `async fn connect_with(uri: &str, headers: &[(&str, &str)]) -> Result<(ClientStream, u16), u16>`: `let mut builder = ClientRequestBuilder::new(uri.parse().unwrap()); for &(key, value) in headers { builder = builder.with_header(key, value); }` then `let outcome = tokio::time::timeout(Duration::from_secs(2), tokio_tungstenite::connect_async(builder)).await.expect("handshake finished in time");` (the timeout wraps the future, so `outcome` is `Result<(stream, response), WsError>`); match `Ok((stream, response))` → `Ok((stream, response.status().as_u16()))`; `Err(WsError::Http(response))` → `Err(response.status().as_u16())`; `Err(e)` → panic.
   - `async fn wait_registry_len(reg: &WsConnectionRegistry, expected: usize)`: `tokio::time::timeout(Duration::from_secs(2), async { loop { if reg.len() == expected { break; } tokio::task::yield_now().await; } }).await.expect("registry reached expected length")`.
   - `async fn send_broadcast(uri: &str, text: &str)`: create `WsComponent::new().create_endpoint(uri, &NoOpComponentContext).unwrap().create_producer(Arc::new(NoopRuntimeObservability), &ProducerContext::default()).unwrap()`; build `Exchange::new(CamelMessage::new(CamelBody::Text(text.to_string())))`; `set_header("CamelWsSendToAll", serde_json::Value::Bool(true))`; `tokio::time::timeout(Duration::from_secs(2), producer.oneshot(exchange)).await.expect("broadcast finished in time").unwrap();`.
   - `async fn recv_text(stream: &mut ClientStream) -> String`: `tokio::time::timeout(Duration::from_secs(2), async { loop { match stream.next().await { Some(Ok(ClientMessage::Text(t))) => break t.to_string(), Some(Ok(ClientMessage::Ping(_))) | Some(Ok(ClientMessage::Pong(_))) => continue, Some(Ok(ClientMessage::Close(_))) => panic!("client closed before broadcast"), None => panic!("client stream ended"), Some(Err(e)) => panic!("client read error: {e}"), Some(Ok(_)) => continue } } }).await.expect("broadcast received in time")`.
   - A helper `fn cookie_header(token: &str) -> String` returning `format!("session={token}")`.
5. Add tests:
   - `ws_authorized_role_missing_rejected_403_no_broadcast` (T1): harness with `plan_only_sec_ctx(authorized_role_plan(), provider_registry())` (NO context policy field — the compiled plan is the only policy source); `connect_with(&uri, &[("Cookie", &cookie_header(TOKEN_NO_ROLE))])` asserts `Err(403)`; `assert_eq!(h.path_registry.len(), 0, "role-rejected client must not register")`; `send_broadcast(&h.uri, "authz-broadcast").await`; `assert_eq!(h.path_registry.len(), 0, "broadcast must not create or reach a rejected connection")`; `h.consumer.stop().await.unwrap();`.
   - `ws_authorized_role_present_upgrades_and_receives_broadcast` (T2): same route (`plan_only_sec_ctx(authorized_role_plan(), provider_registry())`); `connect_with` with `TOKEN_ROLE` cookie returns `Ok((mut client, 101))`; `wait_registry_len(&h.path_registry, 1).await`; `send_broadcast(&h.uri, "authz-broadcast").await`; `assert_eq!(recv_text(&mut client).await, "authz-broadcast")`; stop.
   - `ws_authorized_mixed_clients_broadcast_reaches_admitted_only` (T3): same route (`plan_only_sec_ctx(authorized_role_plan(), provider_registry())`); rejected client `connect_with(TOKEN_NO_ROLE)` → `Err(403)`; admitted client `connect_with(TOKEN_ROLE)` → `Ok((mut admitted, 101))`; `wait_registry_len(&h.path_registry, 1).await`; `send_broadcast(&h.uri, "mixed-broadcast").await`; `assert_eq!(recv_text(&mut admitted).await, "mixed-broadcast")`; `assert_eq!(h.path_registry.len(), 1)`; stop.
   - `ws_authenticated_plan_without_roles_still_upgrades` (T4): `let calls = Arc::new(AtomicUsize::new(0));` ctx = `sec_ctx(authenticated_plan(), provider_registry(), Arc::new(CountingPolicy { calls: Arc::clone(&calls) }))`; connect with `TOKEN_NO_ROLE` → `Ok((_stream, 101))`; `wait_registry_len(&h.path_registry, 1).await`; `assert_eq!(calls.load(Ordering::SeqCst), 0, "Authenticated plan must not evaluate a policy at upgrade")`; stop.
   - `ws_origin_rejected_before_authentication_and_policy` (guard G1): `let provider_calls = Arc::new(AtomicUsize::new(0));` `let providers = ProviderRegistry::new(); providers.register(PROVIDER, ProviderEntry { authenticator: Arc::new(CountingProvider { calls: Arc::clone(&provider_calls), principal: principal_with_roles(vec!["otro"]) }), audience_binding: None });` `let policy_calls = Arc::new(AtomicUsize::new(0));` `let counting = Arc::new(CountingPolicy { calls: Arc::clone(&policy_calls) });` `let plan = authorized_plan_with(counting.clone());` `let ctx = sec_ctx(plan, Arc::new(providers), counting);` (SAME Arc in the plan's `Authorized(policy)` and in `SecurityContext::policy`, so either evaluation site increments the asserted counter); harness with `|cfg| cfg.allow_origin = "https://allowed.example".into()` and that ctx; `connect_with(&h.uri, &[("Origin", "http://evil.example"), ("Cookie", &cookie_header(TOKEN_ROLE))])` → `Err(403)`; assert both counters are 0 and `h.path_registry.len() == 0`; stop.
   - `ws_authorized_missing_credential_rejected_401_no_policy_eval` (guard G2): `let policy_calls = Arc::new(AtomicUsize::new(0));` `let counting = Arc::new(CountingPolicy { calls: Arc::clone(&policy_calls) });` `let plan = authorized_plan_with(counting.clone());` `let ctx = sec_ctx(plan, provider_registry(), counting);` (same Arc in plan and context); harness with that ctx; `connect_with(&h.uri, &[])` → `Err(401)` AND `connect_with(&h.uri, &[("Cookie", "session=SENTINEL_NOT_A_TOKEN")])` → `Err(401)` (missing and invalid credentials both precede authorization); assert policy counter 0 and registry len 0; stop.
   - `ws_authorized_authenticate_unavailable_maps_503_no_policy_eval` (guard G3): build `let providers = ProviderRegistry::new(); providers.register(PROVIDER, ProviderEntry { authenticator: Arc::new(UnavailableProvider), audience_binding: None });` `let policy_calls = Arc::new(AtomicUsize::new(0));` `let counting = Arc::new(CountingPolicy { calls: Arc::clone(&policy_calls) });` `let plan = authorized_plan_with(counting.clone());` `let ctx = sec_ctx(plan, Arc::new(providers), counting);` (same Arc in plan and context); harness with that ctx; `connect_with` with `TOKEN_ROLE` cookie → `Err(503)`; assert policy counter 0 and registry len 0; stop.
6. Run `cargo test -p camel-component-ws --test ws_upgrade_authorization_test` at baseline (branch head has no implementation yet) and record the transcript: T1 and T3 MUST FAIL (currently 101 instead of 403); T2, T4 and the three guard tests MUST PASS.

**Tests:** (executable spec; command filter runs one test each)
- `ws_authorized_role_missing_rejected_403_no_broadcast` — setup: real consumer harness, `Authorized(RolePolicy(["otro"], all_required=true))`, cookie source, native provider minting no-role principal for `TOKEN_NO_ROLE` → action: upgrade with `session=TOKEN_NO_ROLE`, then `CamelWsSendToAll=true` broadcast → assert: upgrade returns HTTP 403; registry `len()==0` before and after broadcast → expected: FAIL at baseline (RED), PASS after Task 2.1.
- `ws_authorized_role_present_upgrades_and_receives_broadcast` — setup: same route, `TOKEN_ROLE` principal has `roles=["otro"]` → action: upgrade, bounded wait for registry len 1, broadcast `"authz-broadcast"` → assert: status 101 and client text equals `"authz-broadcast"` → expected: PASS at baseline (green guard).
- `ws_authorized_mixed_clients_broadcast_reaches_admitted_only` — setup: same route → action: rejected+admitted upgrades, bounded wait registry len 1, broadcast `"mixed-broadcast"` → assert: rejected `Err(403)`, admitted `Ok(101)` receives `"mixed-broadcast"`, registry len 1 → expected: FAIL at baseline (RED).
- `ws_authenticated_plan_without_roles_still_upgrades` — setup: `Authenticated` plan, `CountingPolicy` stub → action: upgrade with role-less token → assert: 101 and policy counter 0 → expected: PASS at baseline (green guard).
- `ws_origin_rejected_before_authentication_and_policy` — setup: `allow_origin = "https://allowed.example"`, `Authorized` plan whose PLAN carries `CountingPolicy` (counter `policy_calls`), counting provider → action: upgrade with `Origin: http://evil.example` and valid cookie → assert: 403, both counters 0, registry len 0 → expected: PASS at baseline (green guard).
- `ws_authorized_missing_credential_rejected_401_no_policy_eval` — setup: `Authorized` plan whose PLAN carries `CountingPolicy` → action: upgrade with no cookie, then with an invalid cookie → assert: both 401 and policy counter 0, registry len 0 → expected: PASS at baseline (green guard).
- `ws_authorized_authenticate_unavailable_maps_503_no_policy_eval` — setup: `Authorized` plan whose PLAN carries `CountingPolicy`, provider returns `AuthProviderUnavailable` → action: upgrade with cookie token → assert: 503 and policy counter 0 → expected: PASS at baseline (green guard).

**Acceptance:**
- `cargo test -p camel-component-ws --test ws_upgrade_authorization_test --no-run` exits 0.
- Baseline run transcript recorded in the task report: exact per-test outcome with the red/green split above (T1, T3 red for the right reason: `Ok(101)` instead of `Err(403)`).
- `cargo fmt --check --all` exits 0 and `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-no-free-port`, `cargo xtask lint-unbounded-wait` exit 0 with no new findings (ratchet counts unchanged).

- [x] 1.1

### Task 1.2: T5a/T5b — request-dependent denial and evaluation-error mapping

**Files:**
- `crates/components/camel-ws/tests/ws_upgrade_authorization_test.rs` (modified)

**Steps:**
1. Add the imports first used by this task: `std::collections::HashMap`, `std::collections::HashSet`, `std::sync::Mutex`, `camel_api::AuthPrincipal` (needed for `c.principal()`), and `camel_auth::read_carrier`. Then add `struct CapturedAdmission { body_is_empty: bool, headers: HashMap<String, serde_json::Value>, carrier_subject: Option<String> }`.
2. Add `struct DenyingShapePolicy { captured: Arc<Mutex<Option<CapturedAdmission>>> }` implementing `SecurityPolicy`: `evaluate(&self, exchange: &mut Exchange, _auth: &AuthContext<'_>)`: capture `matches!(exchange.input.body, CamelBody::Empty)`, `exchange.input.headers.clone()`, and `read_carrier(exchange).map(|c| c.principal().subject.clone())`; then decide BY CONTENT: if `exchange.input.body.as_text() == Some("allow-fixture")` return `Ok(AuthorizationDecision::Granted { principal: principal_with_roles(vec!["otro"]) })`; otherwise return `Ok(AuthorizationDecision::Denied { reason: "denied by admission stub".into(), required: vec!["otro".into()], actual: vec![] })`. Do NOT override `is_request_independent` (the trait default must stay `false`).
3. Add `struct UnavailablePolicy` implementing `SecurityPolicy`: `evaluate` returns `Err(CamelError::AuthProviderUnavailable("fixture: policy backend unreachable".into()))`.
4. Add a test-only `struct StubAuth { principal: Principal }` implementing `AuthPrincipal` (`principal(&self) -> &Principal`; `provider_id(&self) -> &str` returns `PROVIDER`), used for a direct content-decision probe.
5. Add `ws_authorized_request_dependent_policy_denies_403` (T5a): `let captured = Arc::new(Mutex::new(None));` `let policy = Arc::new(DenyingShapePolicy { captured: Arc::clone(&captured) });` `assert!(!policy.is_request_independent(), "fixture must stay request-dependent");` plan = `RouteSecurityPlan { access_mode: AccessMode::Authorized(policy.clone()), provider_ref: Some(PROVIDER.into()), transport: TransportId::Ws, credential_sources: cookie_sources(), audience_binding: None }`; ctx = `sec_ctx(plan, provider_registry(), Arc::new(RolePolicy::new(vec!["otro".into()], true)))`; harness; `connect_with(&h.uri, &[("Cookie", &cookie_header(TOKEN_ROLE)), ("X-Client-Choose", "resource=anything")])` → `Err(403)`; `assert_eq!(h.path_registry.len(), 0)`; take `captured` and assert: `body_is_empty == true`; key set `headers.keys().cloned().collect::<HashSet<_>>() == HashSet::from(["CamelWsPath".to_string(), "CamelWsRemoteAddress".to_string()])`; `headers["CamelWsPath"] == serde_json::Value::String(PATH.into())`; `headers["CamelWsRemoteAddress"].is_string()`; `carrier_subject == Some(SUBJECT.to_string())`; then exercise the content-dependent decision directly: `let mut probe = Exchange::new(CamelMessage::new(CamelBody::Text("allow-fixture".into()))); let stub = StubAuth { principal: principal_with_roles(vec!["otro"]) }; let decision = policy.evaluate(&mut probe, &AuthContext { principal: &stub, transport: TransportId::Ws }).await.unwrap(); assert!(matches!(decision, AuthorizationDecision::Granted { .. }), "fixture must grant for the nonempty fixture body");`; stop.
6. Add `ws_authorized_policy_provider_unavailable_maps_503` (T5b): plan with `AccessMode::Authorized(Arc::new(UnavailablePolicy))`; ctx = `sec_ctx(plan, provider_registry(), Arc::new(RolePolicy::new(vec!["otro".into()], true)))`; harness; connect with `TOKEN_ROLE` cookie → `Err(503)`; `assert_eq!(h.path_registry.len(), 0)`; stop.
7. Run both at baseline (no implementation yet); record the RED transcript (both currently 101; T5a captured is `None`).

**Tests:** (executable spec)
- `ws_authorized_request_dependent_policy_denies_403` — setup: `Authorized` plan holding content-dependent `DenyingShapePolicy` (grants only for body text `"allow-fixture"`, default `is_request_independent() == false`), cookie token with role, extra handshake header `X-Client-Choose` → action: upgrade, plus a direct `evaluate` probe with body `"allow-fixture"` → assert: HTTP 403, registry len 0, captured admission Exchange has `Body::Empty`, header name set exactly `{CamelWsPath, CamelWsRemoteAddress}`, `CamelWsPath == PATH`, `CamelWsRemoteAddress` is a JSON string, `read_carrier` subject `SUBJECT`; the probe returns `Granted` (proving the stub is content-dependent) → expected: FAIL at baseline (RED: 101), PASS after Task 2.1.
- `ws_authorized_policy_provider_unavailable_maps_503` — setup: `Authorized` plan holding `UnavailablePolicy`, cookie token with role → action: upgrade → assert: HTTP 503, registry len 0 → expected: FAIL at baseline (RED: 101), PASS after Task 2.1.

**Acceptance:**
- Baseline transcript recorded: both tests fail red (101 instead of 403/503).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-no-free-port`, `cargo xtask lint-unbounded-wait` exit 0.

- [x] 1.2

### Task 1.3: Stale-binding regression + `ws_upgrade_error_unauthorized_is_403` unit test

**Files:**
- `crates/components/camel-ws/tests/ws_upgrade_authorization_test.rs` (modified)
- `crates/components/camel-ws/src/lib.rs` (modified — unit test only, inside the existing `mod tests` near `ws_upgrade_error_unauthenticated_is_401`)

**Steps:**
1. Add the Task 1.3 imports that the earlier tasks do not carry: `std::sync::atomic::AtomicBool`, `axum::Router`, `axum::extract::ws::Message as ServerWsMessage`, `tokio::sync::RwLock`, `camel_component_ws::{WsAppState, WsPathConfig, dispatch_handler}` (Task 1.2 already imported `HashMap`, `Mutex`, `HashSet`). Then add `struct GatedAuthenticator { entered: mpsc::UnboundedSender<()>, release: Arc<tokio::sync::Semaphore>, principal: Principal }` implementing `TokenAuthenticator`: `authenticate_bearer` sends `()` on `entered` then awaits `let _permit = self.release.acquire().await.expect("release semaphore open");` and returns `Ok(self.principal.clone())`.
2. Add `fn ws_state_with(sec_ctx: SecurityContext, registry: Arc<WsConnectionRegistry>) -> (WsAppState, mpsc::Receiver<ExchangeEnvelope>)`: mirror `kernel_auth_test.rs`'s `make_app_state` (a `HashMap<String, mpsc::Sender<ExchangeEnvelope>>` wrapped in `Arc<RwLock<_>>` for `dispatch`, `DashMap` for `path_configs` and `path_policies`, `Arc<AtomicBool>` `server_error`, `in_flight: Arc::default()`) but insert `Arc::clone(&registry)` into `registries` under `PATH`, `WsPathConfig { max_connections: 100, max_message_size: 65536, heartbeat_interval: Duration::ZERO, idle_timeout: Duration::ZERO, allow_origin: "*".into() }`, `path_policies.insert(PATH, sec_ctx)`, `dispatch` containing one `(PATH, tx)` and return `(state, rx)`.
3. Add `ws_stale_upgrade_does_not_register_into_replacement_binding`:
   - Build `let registry = ProviderRegistry::new();` (no `authn_cache` — the gate must not be skipped by a cached principal) and register `GatedAuthenticator` under `PROVIDER` with `entered`/`release` (`Arc::new(Semaphore::new(0))`) and `principal_with_roles(vec!["otro"])`; bind `let gated_provider_registry = Arc::new(registry);`.
   - `let old_registry = Arc::new(WsConnectionRegistry::new()); let (old_tx, _old_rx) = mpsc::channel::<ExchangeEnvelope>(16);` state = `ws_state_with(sec_ctx(authorized_role_plan(), Arc::clone(&gated_provider_registry), Arc::new(RolePolicy::new(vec!["otro".into()], true))), Arc::clone(&old_registry))` (pass the Arcs by clone so both stay usable later) — note `ws_state_with` builds its own dispatch sender; after it returns, replace the dispatch entry with `old_tx` under a BOUNDED acquisition: `let mut table = tokio::time::timeout(Duration::from_secs(2), state.dispatch.write()).await.expect("dispatch write guard available"); table.insert(PATH.to_string(), old_tx); drop(table);` keeping the returned `_rx` alive.
   - Serve `Router::new().fallback(dispatch_handler).with_state(state.clone())` on a real `127.0.0.1:0` listener via `tokio::spawn(async move { let _ = axum::serve(listener, app).await; })` (Axum `Serve` is `IntoFuture`, not a `Future`; mirror `kernel_auth_test.rs:147-154`); capture `port` from the listener before the spawn.
   - `let connect_task = tokio::spawn(async move { tokio_tungstenite::connect_async(builder).await });` with `ClientRequestBuilder` for `ws://127.0.0.1:{port}{PATH}` and cookie `session=TOKEN_ROLE`.
   - Bounded wait for the gate: `tokio::time::timeout(Duration::from_secs(2), entered_rx.recv()).await.expect("auth reached gate").expect("entered signal");`
   - Take the test-only dispatch write guard FIRST, while authentication is paused, with a BOUNDED acquisition: `let mut table = tokio::time::timeout(Duration::from_secs(2), state.dispatch.write()).await.expect("dispatch write guard available");`
   - Release authentication while holding the guard: `release.add_permits(1);` and await the client handshake under timeout while the guard is still held: `let joined = tokio::time::timeout(Duration::from_secs(2), connect_task).await.expect("connect finished").expect("task join"); let (mut stream, response) = joined.expect("upgrade handshake accepted"); assert_eq!(response.status(), 101);` (admission has completed; `ws_handler` is parked on its read-guard lookup/verification until the guard drops).
   - While STILL holding `table`, replace ALL FOUR binding entries (remove all, then insert in production order — registry, config, path_policies, dispatch last): `let new_registry = Arc::new(WsConnectionRegistry::new()); let (new_tx, _new_rx) = mpsc::channel::<ExchangeEnvelope>(16); let new_config = WsPathConfig { max_connections: 7, max_message_size: 65536, heartbeat_interval: Duration::ZERO, idle_timeout: Duration::ZERO, allow_origin: "*".into() }; let new_policy_calls = Arc::new(AtomicUsize::new(0)); let new_ctx = sec_ctx(authorized_counting_plan(Arc::clone(&new_policy_calls)), Arc::clone(&gated_provider_registry), Arc::new(RolePolicy::new(vec!["otro".into()], true))); table.remove(PATH); state.path_configs.remove(PATH); state.path_policies.remove(PATH); state.registries.remove(PATH); state.registries.insert(PATH.to_string(), Arc::clone(&new_registry)); state.path_configs.insert(PATH.to_string(), new_config); state.path_policies.insert(PATH.to_string(), new_ctx); table.insert(PATH.to_string(), new_tx); drop(table);` (keep `_new_rx` alive). `path_policies` is rewritten only AFTER HTTP 101, so the baseline's read guard held across `kernel_authenticate().await` is already released; add a comment stating the replacement happens after admission.
   - One bounded concurrent check observes socket closure and replacement-registry population (no blind broadcast after closure): inside `tokio::time::timeout(Duration::from_secs(2), async { loop { ... } })`, each iteration first snapshots `let senders = new_registry.snapshot_senders();` — if non-empty, attempt the broadcast to them (`for tx in &senders { let _ = tx.try_send(ServerWsMessage::Text("stale-broadcast".into())); }`) and return `Err(format!("stale upgrade registered in replacement registry: new_registry.len()={} old_registry.len()={}", new_registry.len(), old_registry.len()))` (registration fails regardless of delivery); otherwise poll the stream once with `stream.next().now_or_never()` (`futures::FutureExt`): `Some(Some(Ok(ClientMessage::Text(t))))` → `Err(format!("received replacement-registry broadcast text: {t}; new_registry.len()={} old_registry.len()={}", ...))`; `Some(Some(Ok(ClientMessage::Close(_)))) | Some(None)` or `Some(Some(Err(_)))` → `Ok(())`; `Some(Some(Ok(_)))` → continue; `None` → `tokio::task::yield_now().await` and re-loop. The outer `.unwrap_or_else(|_| Err("socket stayed open (no close within 2s)".to_string()))` covers timeout. Then `assert!(outcome.is_ok(), "stale upgrade must close and receive no broadcast: {outcome:?}; new_registry.len()={} old_registry.len()={}", new_registry.len(), old_registry.len());`
   - `assert_eq!(new_registry.len(), 0, "stale upgrade must not register in the replacement registry (old_registry.len()={})", old_registry.len());` `assert_eq!(old_registry.len(), 0, "stale upgrade must not register in the old registry");`
   - `server_handle.abort();`
4. At baseline this test MUST FAIL RED: after the guard drops, the baseline `ws_handler` re-reads `state.dispatch`, `state.path_configs` and `state.registries` by path, gets the replacement sender/registry, registers into `new_registry` (len 1) and keeps the socket open. The concurrent bounded check observes the replacement sender, attempts the broadcast, and fails on registration with `new_registry.len()=1 old_registry.len()=0`; if the socket stays open without a sender it fails on the timeout arm instead. With the fix, `ws_handler` holds the snapshotted pre-admission binding and the `same_channel` check against the replacement dispatch sender fails, so it closes without registering (`new_registry.len()` 0, `old_registry.len()` 0).
5. Add the in-crate unit test to `mod tests` in `crates/components/camel-ws/src/lib.rs` right after `ws_upgrade_error_unauthenticated_is_401`:
   `#[test] fn ws_upgrade_error_unauthorized_is_403() { let err = CamelError::Unauthorized("access denied by security policy".into()); let resp = ws_upgrade_auth_error(&err).into_response(); assert_eq!(resp.status(), StatusCode::FORBIDDEN); }`
6. Run `cargo test -p camel-component-ws --lib ws_upgrade_error_unauthorized_is_403` and `cargo test -p camel-component-ws --test ws_upgrade_authorization_test ws_stale_upgrade_does_not_register_into_replacement_binding` at baseline; record both RED transcripts (unit: 500 vs 403; stale: replacement registration observed with `new_registry.len() == 1`, or open-socket timeout).

**Tests:** (executable spec)
- `ws_stale_upgrade_does_not_register_into_replacement_binding` — setup: manual `WsAppState` with old registry/config/sender, `Authorized` plan, gated `TokenAuthenticator` (no authn cache), real listener → action: client upgrade blocks in `authenticate_bearer`; take dispatch write guard (bounded); release authentication; await HTTP 101 under timeout while the guard is held; replace ALL FOUR binding entries (registry, config, path_policies including a new counting plan, dispatch sender) before dropping the guard; then one bounded concurrent check observes socket closure and replacement-registry population (attempts the broadcast when a sender appears; fails on registration regardless of delivery; fails on received text) → assert: 101 response, closure with no text within 2s, `new_registry.len()==0`, `old_registry.len()==0`, failure diagnostic includes both registry lengths → expected: FAIL at baseline (RED: registration observed with `new_registry.len()` 1, or open-socket timeout), PASS after Task 2.2.
- `ws_upgrade_error_unauthorized_is_403` — setup: `CamelError::Unauthorized("access denied by security policy")` → action: `ws_upgrade_auth_error(&err).into_response()` → assert: status 403 → expected: FAIL at baseline (RED: 500), PASS after Task 2.1.

**Acceptance:**
- Baseline transcripts recorded: stale test fails red (replacement registration observed with `new_registry.len()` 1, or open-socket timeout); unit test fails red (500 != 403).
- `cargo test -p camel-component-ws --test ws_upgrade_authorization_test --no-run` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-no-free-port`, `cargo xtask lint-unbounded-wait` exit 0. If `lint-unbounded-wait` flags the bounded `JoinHandle` wait, annotate that exact line with `// allow-test-wait: bounded by surrounding tokio::time::timeout` (do not raise ratchets).

- [x] 1.3

## camel-component-ws implementation

### Task 2.1: Evaluate `Authorized` policy at upgrade + 403 mapping

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Extend the `camel_api::security_policy` import (near line 32) to `{AccessMode, AuthContext, AuthPrincipal, AuthorizationDecision, RouteSecurityPlan, TransportId}`.
2. In `ws_upgrade_auth_error` (near lines 879-891) add one arm before the catch-all: `CamelError::Unauthorized(_) => (StatusCode::FORBIDDEN, "Forbidden"),` — keep `Unauthenticated` 401, `AuthProviderUnavailable` 503, `_` 500, and the single mapping site.
3. In `dispatch_handler`, first clone the security context so NO DashMap read guard is held across the authentication or the new policy await: replace the `if let Some(sec_ctx) = state.path_policies.get(&path) && let Some(kernel) = WsKernelAuth::from_security_context(&sec_ctx)` header with `let sec_ctx_opt = state.path_policies.get(&path).map(|e| e.value().clone());` followed by `if let Some(sec_ctx) = sec_ctx_opt && let Some(kernel) = WsKernelAuth::from_security_context(&sec_ctx)`.
4. Inside the `Ok(carrier)` arm of `kernel_authenticate` (near lines 997-1007) rename the debug event to `"WS upgrade authenticated via kernel"` (it runs before authorization) and match `&kernel.plan.access_mode`:
   - `AccessMode::Authorized(policy)`: build the admission Exchange: `let mut message = CamelMessage::new(CamelBody::Empty); message.set_header("CamelWsPath", serde_json::Value::String(path.clone())); message.set_header("CamelWsRemoteAddress", serde_json::Value::String(remote_addr.clone())); let mut exchange = Exchange::new(message); camel_auth::install_carrier(&mut exchange, &carrier);` — do NOT copy upgrade request headers and do NOT add `CamelWsConnectionKey`.
   - `let auth = AuthContext { principal: &carrier, transport: TransportId::Ws };` then `match policy.evaluate(&mut exchange, &auth).await`:
     - `Ok(AuthorizationDecision::Granted { .. }) => { carrier_opt = Some(carrier); }`
     - `Ok(_) => { state.runtime.metrics().increment_errors(&state.route_id, "e:ws:authz"); tracing::warn!(path = %path, subject = %carrier.principal().subject, "WS upgrade authorization denied"); return ws_upgrade_auth_error(&CamelError::Unauthorized("access denied by security policy".to_string())); }` — `Ok(_)` covers `Denied` and any future decision variant (fail closed), routed through the one mapper.
     - `Err(e) => { state.runtime.metrics().increment_errors(&state.route_id, "e:ws:authz"); tracing::warn!(path = %path, subject = %carrier.principal().subject, "WS upgrade authorization evaluation failed"); return ws_upgrade_auth_error(&e); }` — do NOT log the raw error text or any principal claims; `e` is used only as the mapper input.
   - All other modes: `carrier_opt = Some(carrier)` (unchanged behavior).
5. Do NOT change `enforce_dispatch`, `WsConnectionRegistry`, `Public`/`Authenticated` admission behavior, or add a new `CamelError` variant.
6. Run the green checkpoint with the known-red stale-binding test EXPLICITLY skipped: `cargo test -p camel-component-ws --test ws_upgrade_authorization_test -- --skip ws_stale_upgrade_does_not_register_into_replacement_binding` (T1, T2, T3, T4, T5a, T5b, G1, G2, G3 all green); confirm the stale test is still red until Task 2.2 (`cargo test -p camel-component-ws --test ws_upgrade_authorization_test ws_stale_upgrade_does_not_register_into_replacement_binding` fails as expected — name it in the report); run `cargo test -p camel-component-ws --lib` (including `ws_upgrade_error_unauthorized_is_403` and the existing `ws_upgrade_error_*` tests); run `cargo test -p camel-auth` (typed mapping at the kernel boundary) and `cargo test -p camel-api` (error-handler catch compatibility: `variant_name`/`classify`).

**Tests:** (executable spec)
- `ws_upgrade_error_unauthorized_is_403` — flips GREEN here.
- `ws_authorized_role_missing_rejected_403_no_broadcast`, `ws_authorized_mixed_clients_broadcast_reaches_admitted_only`, `ws_authorized_request_dependent_policy_denies_403`, `ws_authorized_policy_provider_unavailable_maps_503` — flip GREEN here.
- Regression: `ws_authorized_role_present_upgrades_and_receives_broadcast`, `ws_authenticated_plan_without_roles_still_upgrades`, `ws_origin_rejected_before_authentication_and_policy`, `ws_authorized_missing_credential_rejected_401_no_policy_eval`, `ws_authorized_authenticate_unavailable_maps_503_no_policy_eval`, `ws_upgrade_error_provider_unavailable_is_503`, `ws_upgrade_error_generic_processor_error_is_500`, `ws_upgrade_error_unauthenticated_is_401`, `ws_upgrade_projection_of_a_carry_uses_the_primary_status`, and the pre-existing `kernel_auth_test` / `credential_sources_test` suites — all stay GREEN.

**Acceptance:**
- `cargo test -p camel-component-ws --test ws_upgrade_authorization_test -- --skip ws_stale_upgrade_does_not_register_into_replacement_binding` exits 0.
- `cargo test -p camel-component-ws --test ws_upgrade_authorization_test ws_stale_upgrade_does_not_register_into_replacement_binding` still FAILS (expected — fixed by Task 2.2; state it in the report).
- `cargo test -p camel-component-ws --lib` exits 0.
- `cargo test -p camel-auth` exits 0 (typed-mapping owner) and `cargo test -p camel-api` exits 0 (error-handler catch-compatibility owner).
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.
- `cargo xtask lint-metric-labels` and `cargo xtask lint-log-levels` and `cargo xtask lint-log-redaction` exit 0; the renamed authentication debug line logs path/subject/provider only and the new warn lines carry path + subject only (no `error` text, no claims).

- [x] 2.1

### Task 2.2: Admission-state consistency and binding identity through registration

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. `finish_start` (near lines 1616-1655): create the `env_tx` channel first, then take `let mut table = state.dispatch.write().await;` ONCE and, while holding it (no `.await` inside), perform: `state.registries.insert(self.cfg.inner.path.clone(), Arc::clone(&self.registry));`, `state.path_configs.insert(self.cfg.inner.path.clone(), WsPathConfig { max_connections: self.cfg.inner.max_connections, max_message_size: self.cfg.inner.max_message_size, heartbeat_interval: self.cfg.inner.heartbeat_interval, idle_timeout: self.cfg.inner.idle_timeout, allow_origin: self.cfg.inner.allow_origin.clone() });`, `if let Some(ref sec_ctx) = self.security_ctx { state.path_policies.insert(self.cfg.inner.path.clone(), sec_ctx.clone()); }`, and finally `table.insert(self.cfg.inner.path.clone(), env_tx);`. Drop the guard before `global_registries().insert(registry_key.clone(), Arc::clone(&self.registry))`, the in-flight gauge set, the stop-budget capture and the forward-task spawn.
2. `stop` (near lines 1898-1905): keep the in-flight settle wait and the close-frame fan-out before the guard; inside `if let Some(state) = self.server_state.take()` read `had_server_error`, then take `let mut table = state.dispatch.write().await;` ONCE and, while holding it (no `.await` inside), remove in this order: `table.remove(&self.cfg.inner.path);`, `state.path_policies.remove(&self.cfg.inner.path);`, `state.path_configs.remove(&self.cfg.inner.path);`, `state.registries.remove(&self.cfg.inner.path);`. Drop the guard before `global_registries().remove`, `self.server_registry.release`, and `forward_task.abort`.
3. Add a private binding snapshot type next to `WsKernelAuth` (not `pub`):
   `struct WsPathBinding { config: WsPathConfig, registry: Option<Arc<WsConnectionRegistry>>, env_tx: mpsc::Sender<ExchangeEnvelope> }`.
   This keeps `ws_handler` at 7 parameters (socket, state, path, remote_addr, upgrade_headers, carrier_opt, binding) — under `clippy::too_many_arguments`.
4. `dispatch_handler` (near lines 947-967): replace the dispatch-exists check and the later `path_configs`/`path_policies` lookups with one snapshot under the dispatch read guard:
   - `let (path_config, path_registry, sec_ctx, env_tx) = { let table = state.dispatch.read().await; let Some(env_tx) = table.get(&path).cloned() else { return (StatusCode::NOT_FOUND, "no ws endpoint registered for this path").into_response(); }; let path_config = state.path_configs.get(&path).map(|e| e.value().clone()).unwrap_or_default(); let path_registry = state.registries.get(&path).map(|e| Arc::clone(e.value())); let sec_ctx = state.path_policies.get(&path).map(|e| e.value().clone()); (path_config, path_registry, sec_ctx, env_tx) };`
   - Use the snapshotted `path_config` for the origin check, and `if let Some(sec_ctx) = sec_ctx && let Some(kernel) = WsKernelAuth::from_security_context(&sec_ctx)` for authentication and authorization; no second lookup by path after the guard is released.
   - Build `let binding = WsPathBinding { config: path_config, registry: path_registry, env_tx };` and pass it into `ws_handler` (extend the closure and signature with the single `binding` parameter).
5. `ws_handler` (near lines 1062-1145): destructure `let WsPathBinding { config: path_config, registry: path_registry, env_tx } = binding;` in place of the `state.path_configs` read, the `state.dispatch` lookup and the `state.registries` lookup. Create `out_tx`; then, before spawning the writer task, verify and register under the dispatch read guard with no `.await` inside:
   `let binding_current = { let table = state.dispatch.read().await; let current = table.get(&path).is_some_and(|tx| tx.same_channel(&env_tx)); if current && let Some(registry) = &path_registry { registry.insert(connection_key.clone(), out_tx.clone()); } current }; if !binding_current { return; }` (single `if` with a let-chain — avoids `clippy::collapsible_if`).
   Replace later `registry` uses with `path_registry`.
6. Run: `cargo test -p camel-component-ws --test ws_upgrade_authorization_test` (all tests green, including `ws_stale_upgrade_does_not_register_into_replacement_binding`); `cargo test -p camel-component-ws` (lib + all integration suites); `cargo clippy -p camel-component-ws --all-targets -- -D warnings`; `cargo fmt --check --all`.

**Tests:** (executable spec)
- `ws_stale_upgrade_does_not_register_into_replacement_binding` — flips GREEN here (socket closes, both registries len 0, client receives no replacement-registry broadcast).
- Regression (stay GREEN): all `ws_upgrade_authorization_test` tests, `camel-ws` lib tests (including the consumer start/stop suites and the origin test), `camel-ws` `tests/` suites.

**Acceptance:**
- `cargo test -p camel-component-ws` exits 0.
- `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.
- Structural check (report the command outputs): `finish_start` contains NO `.await` between the dispatch write guard acquisition and the dispatch insert (grep the function body in report); `stop` contains NO `.await` inside the guarded removal block; `ws_handler` contains NO `.await` inside the `same_channel` + `insert` block; `dispatch_handler` has no `state.path_policies.get` / `state.path_configs.get` / `state.registries.get` after the snapshot block.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, `cargo xtask lint-cancel-tokens` exit 0.

- [x] 2.2

## Documentation

### Task 3.1: Update CONTEXT.md and the three operator docs

**Files:**
- `crates/components/camel-ws/CONTEXT.md` (modified)
- `docs/src/services/auth.md` (modified)
- `docs/src/yaml-dsl/route-structure.md` (modified)
- `docs/src/yaml-dsl/route-level-config.md` (modified)

**Steps:**
1. `crates/components/camel-ws/CONTEXT.md`: in the `dispatch_handler` paragraph (lines 23-28) replace "Authorization runs in the pipeline security layer against the kernel carrier." with: the admission + per-frame rule — for an `Authorized` plan the policy runs once at upgrade against an admission Exchange (empty body, `CamelWsPath` and `CamelWsRemoteAddress` only, carrier installed; no copied handshake headers) and a denial rejects with 403 before the upgrade with no registry insert; `Public` and `Authenticated` plans perform no policy evaluation at upgrade; the per-frame policy layer keeps evaluating every inbound frame; the dispatch entry, compiled plan, path config and connection registry are published/removed under one dispatch write guard and an in-flight upgrade verifies the same binding (dispatch sender identity) before registering.
2. `crates/components/camel-ws/CONTEXT.md`: in the credential-sources paragraph (lines 136-143) state that `ws:`/`mcp:` forbid `query_param` and `grpc:` forbids `query_param` and `cookie` at route load, while `http:`/`wasm:` http-listener sources accept all four; keep only the `access_token`/`token` defaults as defensively redacted query names. Remove any wording implying a query-param source is usable on `ws:`.
3. `docs/src/services/auth.md`: in `## Credential sources` after the four-row source table add a per-transport restriction table: `http:` and `wasm:` source routes — none non-carryable; `ws:` and `mcp:` — `query_param`; `grpc:` — `query_param`, `cookie` (with the `authorization_header`/`header` metadata mapping). State the rejection happens at route load. Rewrite the `ws://` paragraph (lines 119-123) to state that a server-mode `ws://`/`wss://` route whose plan is `Authorized` evaluates its policy at the upgrade handshake against an admission Exchange with an EMPTY BODY, a denial returns `403` at the upgrade (no connection, no pushes), and the per-frame policy layer continues to evaluate inbound frames; `Authenticated` and `Public` plans perform no policy evaluation at upgrade; state that a policy requiring frame content can deny the handshake (fail closed).
4. `docs/src/yaml-dsl/route-structure.md`: after the `credential_sources` table (lines 100-106) add the same per-transport restriction note (ws/mcp no `query_param`; grpc no `query_param`/`cookie`; http/wasm all four; rejected at load), and add a sentence that a server-mode `from: ws://`/`wss://` route with an `Authorized` plan evaluates `security_policy` at the upgrade handshake and a denied principal gets `403` with no connection (while `Authenticated` and `Public` evaluate no policy at upgrade).
5. `docs/src/yaml-dsl/route-level-config.md`: under `## Security policy config`, after the field table (lines 76-87) add a note: per-transport `credential_sources` restrictions (`ws:`/`mcp:` reject `query_param`; `grpc:` rejects `query_param` and `cookie`; `http:` and `wasm:` source routes accept all four; rejected at route load) and that on server-mode `ws:`/`wss:` paths an `Authorized` plan's `roles`/`scopes` denial returns `403` at the upgrade handshake (`Authenticated` and `Public` plans do not evaluate policy at upgrade).
6. Keep prose in English, use the canonical requirement wording, and do not break existing links or citations.

**Tests:** (executable spec — doc checks)
- `cargo xtask lint-doc-links` — no dangling markdown links → exit 0.
- `cargo xtask lint-context-citations` — CONTEXT.md citations resolve (Rule A/B/C/D) → exit 0.
- `cargo test -p camel-core --lib compilation_rejects_` — the named backing tests `compilation_rejects_queryparam_on_mcp_and_ws` and `compilation_rejects_cookie_on_grpc` stay GREEN (they own the new `security` delta scenarios).

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0; `cargo xtask lint-context-citations` exits 0.
- `cargo test -p camel-core --lib compilation_rejects_` exits 0 with both named tests passing.
- `rg -n "Authorization runs in the pipeline" crates/components/camel-ws/CONTEXT.md` returns no hit.
- All four files show the per-transport restriction text and the ws 403-at-upgrade statement; `docs/src/services/auth.md` states the upgrade evaluation uses an empty body and that a policy requiring frame content can deny the handshake.

- [x] 3.1
