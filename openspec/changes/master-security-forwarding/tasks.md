# Tasks: master-security-forwarding

Single-phase change. All test commands run in the worktree
`/home/shared/rust-camel-worktrees/master-security-forwarding` with
`CARGO_TARGET_DIR=/home/shared/tmp/master-security-forwarding/target` and
`TMPDIR=/home/shared/tmp`.

## camel-core

### Task 1.1: Write red-first camel-core classification, non-HTTP capability, and staging tests

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext_tests.rs` (modified)
- `crates/camel-core/tests/embedding_dispatch_auth_test.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified — test-visible rejection constants only; no behavior change in this task)

**Steps:**
1. In `route_security.rs`, add two new constants alongside the existing 849
   constant (keep `WRAPPED_SERVER_SECURITY_REJECTION` and its rejection branch
   unchanged in this task so the baseline compiles):
   `pub(crate) const NESTED_WRAPPER_REJECTION: &str = "nested wrapper chains are not supported";`
   and
   `pub(crate) const WRAPPED_NON_SERVER_SECURITY_REJECTION: &str = "security declaration requires a server delegate transport";`.
   No behavior change in this task.
2. In `route_compiler_ext_tests.rs`, replace `assert_wrapped_rejection`'s
   fixed constant check with `assert_wrapped_error(err, route_id, fragment)`
   that matches `CamelError::RouteError(msg)`, asserts `msg.contains(route_id)`
   and `msg.contains(fragment)`.
3. Replace the three 849 rejection tests with compile-success tests (same
   fixtures `StubAuth`, `providers(1, None)`, `allow_policy_config()`,
   `WRAPPED_HTTP_URI`):
   - `wrapped_http_authenticated_only_compiles_authenticated_plan`: def with
     route id `"wrapped-auth"`, `.with_security_authenticator(Arc::new(StubAuth))`,
     `.with_provider_registry(Arc::new(providers(1, None)))`; call
     `compile_route_security_plan(&def, &providers(1, None))`; assert
     `Ok(Some(plan))`, `matches!(plan.access_mode, AccessMode::Authenticated)`,
     `plan.provider_ref == Some("idp-a".to_string())`,
     `plan.transport == TransportId::Http`, and
     `plan.credential_sources == vec![CredentialSource::AuthorizationHeader]`.
   - `wrapped_http_provider_only_compiles_authenticated_plan`: route id
     `"wrapped-provider"`, `.with_security_provider("idp-a")`,
     `.with_provider_registry(Arc::new(providers(1, None)))`; assert
     `plan.access_mode` is `Authenticated`, `provider_ref == Some("idp-a")`,
     `transport == TransportId::Http`.
   - `wrapped_http_policy_compiles_authorized_plan`: route id
     `"wrapped-policy"`, `.with_security_policy(allow_policy_config())`,
     `.with_provider_registry(Arc::new(providers(1, None)))`; assert
     `matches!(plan.access_mode, AccessMode::Authorized(_))`,
     `provider_ref == Some("idp-a")`, `transport == TransportId::Http`.
4. Add compile tests:
   - `wrapped_grpc_cookie_credential_source_rejected`: def
     `RouteDefinition::new("master:lock:grpc://127.0.0.1:9090/svc", vec![])`
     route id `"wrapped-grpc-cookie"`, policy
     `SecurityPolicyConfig::new(AllowPolicy).with_credential_sources(vec![CredentialSource::Cookie { name: "sid".into() }])`,
     `.with_provider_registry(Arc::new(providers(1, None)))`; compile; assert
     `Err(RouteError(msg))` where `msg` contains `"wrapped-grpc-cookie"`,
     `"Cookie"`, and `"grpc"`.
   - `wrapped_ws_policy_transport_is_ws`: assert
     `transport_from_uri("master:lock:ws://127.0.0.1:8080/x") == TransportId::Ws`
     and `transport_from_uri("master:lock:wss://127.0.0.1:8443/x") == TransportId::Ws`;
     compile a `master:lock:ws://127.0.0.1:8080/x` def with
     `allow_policy_config()` + registry; assert
     `plan.transport == TransportId::Ws` and `Authorized`.
   - `wrapped_non_server_security_rejected_naming_route`: two defs on
     `master:lock:timer:tick?period=1000`, ids `"wrapped-timer-policy"` with
     `allow_policy_config()` + registry, and `"wrapped-timer-auth"` with
     `.with_security_authenticator(Arc::new(StubAuth))` + registry; each
     compile returns `Err` matching `assert_wrapped_error(_, id, WRAPPED_NON_SERVER_SECURITY_REJECTION)`.
   - `nested_wrapper_chain_rejected_naming_route`: def
     `RouteDefinition::new("master:outer:master:inner:http://127.0.0.1:0/x", vec![])`
     route id `"wrapped-nested"`; compile; assert `Err` matching
     `assert_wrapped_error(_, "wrapped-nested", NESTED_WRAPPER_REJECTION)`.
   - `rejected_wrapped_shapes_parity_across_entry_points` (`#[tokio::test]`):
     table-driven over three shapes, building a FRESH `RouteDefinition` for
     each call:
     (a) nested chain `master:outer:master:inner:http://127.0.0.1:0/x` id
     `"parity-nested"` expecting `NESTED_WRAPPER_REJECTION`; (b) over-depth
     chain around `http://127.0.0.1:0/x` id `"parity-depth"` expecting the
     depth message `"maximum wrapper depth"`; (c) secured non-server
     `master:lock:timer:tick?period=1000` with `allow_policy_config()` +
     `providers(1, None)` id `"parity-nonserver"` expecting
     `WRAPPED_NON_SERVER_SECURITY_REJECTION`. For each shape assert FOUR
     entry points produce the same route-naming fragment:
     `compile_route_security_plan(&def, &providers(1, None))` is
     `Err(RouteError(msg))` containing the route id and expected fragment;
     `recording_controller(&["master"]).compile_route_definition(fresh_def())`
     is `Err(RouteError(msg))` containing the same;
     `compile_route_definition_with_generation(fresh_def(), 1)` is
     `Err(RouteError(msg))` containing the same; and managed staging
     `recording_controller(&["master"]).add_route(fresh_def()).await` is
     `Err(RouteError(msg))` containing the same. Use a helper that builds a
     fresh def per shape/call because `RouteDefinition` is not `Clone`.
5. Keep `wrapped_http_no_security_compiles_public_http_plan`,
   `wrapped_non_server_compiles_no_plan`, and `over_depth_wrapper_chain_rejected`
   as they are.
6. Replace the three staging rejection tests and the embedding rejection test:
   - In `route_compiler_ext_tests.rs`: `embedding_compile_accepts_wrapped_http_security`
     — two fresh `wrapped_embed_def()` values;
     `controller.compile_route_definition(def_a)` and
     `compile_route_definition_with_generation(def_b, 1)` both return `Ok`
     (no error); also assert both returned `BoxProcessor`s deny a
     carrier-less Exchange with `CamelError::Unauthenticated` (direct `Http`
     classification is asserted by
     `wrapped_http_authenticated_only_compiles_authenticated_plan` and the
     staging success tests below; the sentinel-step proof lives in the
     dedicated integration test below using its existing helpers).
   - In `crates/camel-core/tests/embedding_dispatch_auth_test.rs`: add
     `embedding_compile_wrapped_http_security_denies_carrierless`. Do NOT
     reuse `authed_def` (it hardcodes an unwrapped URI): build a FRESH
     `RouteDefinition` for each entry point (the type is not `Clone`) from
     `RouteDefinition::new("master:lock:http://127.0.0.1:18091/api", vec![recording_step(&calls)])`
     `.with_route_id("embed-wrapped-authed")`,
     `.with_security_authenticator(Arc::new(StubAuth))`,
     `.with_security_provider("idp-a")`,
     `.with_provider_registry(providers(&["idp-a"]))`; call
     `compile_route_definition` on the first and
     `compile_route_definition_with_generation(def, 1)` on the second, then
     assert each denies a carrierless exchange with `Unauthenticated` via
     `assert_dispatch_denied` and that `calls` stays 0 (no silent gate
     omission).
   - `staging_accepts_wrapped_http_authenticated`: socket-free
     `recording_controller(&["master"])`; def `master:lock:http://127.0.0.1:18080/x`
     route id `"wrapped-auth-stage"` with authenticator + provider registry;
     `controller.add_route(def)` returns `Ok`; `controller.routes.get("wrapped-auth-stage")`
     compiled plan is `Authenticated`/Http/`provider_ref Some("idp-a")` and
     `credential_sources == vec![CredentialSource::AuthorizationHeader]`
     (the default source); `controller.start_route("wrapped-auth-stage")`
     returns `Ok`; recorded log contains `"plan:master:http"` before
     `"start:master"`.
   - `staging_accepts_wrapped_http_provider_only`: same with
     `.with_security_provider("idp-a")`, id `"wrapped-provider-stage"`,
     `Authenticated`/Http and the default `AuthorizationHeader` source;
     `add_route` and `start_route` `Ok`.
   - `staging_accepts_wrapped_http_policy`: same with
     `.with_security_policy(allow_policy_config())`, id `"wrapped-policy-stage"`,
     `Authorized`/Http; `add_route` and `start_route` `Ok`.
   Keep the four gate tests (`start_wrapped_public_nonloopback_rejected_by_exposure_gate`,
   `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`,
   `start_wrapped_loopback_public_starts`,
   `start_wrapped_public_nonloopback_acknowledged_starts`) unchanged; each
   keeps its socket-free comment. Retained scenario coverage map (keep these
   existing tests green, do not duplicate them): `route_compiler_ext_tests.rs`
   covers every server route plan, sole/zero/multiple provider resolution,
   declared-never-downgraded, compile-only same plan, embedding classification
   failure, non-consumer no plan, `transport_from_uri`/plan classification;
   `route_security.rs` `mod route_security_tests` covers managed hot-reload
   swap, denial-before-readiness, and half-open reservation; and
   `embedding_dispatch_auth_test.rs` covers public-entry-point denial,
   sentinel, error-handler, admittance, foreign provider, Public, direct, and
   classification-failure parity; `route_controller_trait.rs` `bind_key_tests`
   covers the exposure-gate bind key.
7. Run the tests BEFORE the production change:
   `cargo test -p camel-core --lib --features test-support compile_route_security`,
   `cargo test -p camel-core --lib --features test-support bind_key`, and
   `cargo test -p camel-core --test embedding_dispatch_auth_test`. The
   baseline must COMPILE (both old and new constants exist; no compiler
   errors); record assertion/behavior failures only: the compile-success,
   embedding (`embedding_compile_accepts_wrapped_http_security` and
   `embedding_compile_wrapped_http_security_denies_carrierless`),
   staging-accept, `parity`, and `wrapped_ws_policy_transport_is_ws` tests are
   RED; `wrapped_grpc_cookie_credential_source_rejected` and both reject tests
   (`nested_*`, `wrapped_non_server_security_rejected_*`) fail with wrong
   error text or `Ok(None)`; `wrapped_*_no_security`,
   `wrapped_non_server_compiles_no_plan`, `over_depth_wrapper_chain_rejected`,
   all four gate tests, and `bind_key` tests are GREEN.

**Tests:** (executable spec)
- `wrapped_http_authenticated_only_compiles_authenticated_plan` — def with authenticator + sole provider → `compile_route_security_plan` → `Ok(Some(Authenticated, Http, provider_ref Some("idp-a"), [AuthorizationHeader]))`; command `cargo test -p camel-core --lib --features test-support wrapped_http_authenticated_only_compiles_authenticated_plan`; expected RED before Task 1.2.
- `wrapped_http_provider_only_compiles_authenticated_plan` — provider-only def → compile → `Ok(Some(Authenticated, Http, Some("idp-a")))`; same command pattern; expected RED before Task 1.2.
- `wrapped_http_policy_compiles_authorized_plan` — policy def → compile → `Ok(Some(Authorized, Http, Some("idp-a")))`; expected RED before Task 1.2.
- `wrapped_grpc_cookie_credential_source_rejected` — wrapped grpc with Cookie source → compile → `Err(RouteError)` containing route id + `Cookie` + `grpc`; expected RED before Task 1.2 (849 rejection text lacks Cookie/grpc).
- `wrapped_ws_policy_transport_is_ws` — wrapped ws/wss → `transport_from_uri` and compiled plan are `TransportId::Ws`; expected RED before Task 1.2.
- `wrapped_non_server_security_rejected_naming_route` — wrapped timer with policy/authenticator → compile → `Err` containing route id + `WRAPPED_NON_SERVER_SECURITY_REJECTION`; expected RED before Task 1.2.
- `nested_wrapper_chain_rejected_naming_route` — nested master URI → compile → `Err` containing route id + `NESTED_WRAPPER_REJECTION`; expected RED before Task 1.2.
- `rejected_wrapped_shapes_parity_across_entry_points` — nested, over-depth, and secured non-server shapes each rejected with the same route-naming fragment by `compile_route_security_plan`, `compile_route_definition`, `compile_route_definition_with_generation`, and managed `add_route`; expected RED before Task 1.2 (assertion failures, not compile errors).
- `embedding_compile_accepts_wrapped_http_security` — both embedding entry points on wrapped security def → `Ok`; each pipeline denies a carrierless Exchange with `Unauthenticated` before a sentinel step runs; `embedding_compile_wrapped_http_security_denies_carrierless` in `embedding_dispatch_auth_test.rs` asserts the same with existing sentinel helpers; expected RED before Task 1.2.
- `staging_accepts_wrapped_http_authenticated` / `_provider_only` / `_policy` — socket-free stub master staging `add_route` → `Ok`, plan fields asserted (including default `AuthorizationHeader` source on the authenticated case), `start_route` → `Ok`, log `plan:master:http` before `start:master`; expected RED before Task 1.2.
- Retained GREEN guards: `wrapped_http_no_security_compiles_public_http_plan`, `wrapped_non_server_compiles_no_plan`, `over_depth_wrapper_chain_rejected`, four `start_wrapped_*` gate tests, `bind_key_tests::*`.

**Acceptance:**
- All listed test functions exist and compile; baseline run record shows the expected RED/GREEN split.
- No test binds a socket; every socket-free staging/gate test keeps its comment naming `18080`/`18099` as bind keys only.
- `cargo test -p camel-core --lib --features test-support compile_route_security` and `cargo test -p camel-core --test embedding_dispatch_auth_test` run and show the recorded split; retained public-entry-point scenarios stay covered by the existing tests in `embedding_dispatch_auth_test.rs`.

- [x] 1.1

### Task 1.2: Classify wrapped routes by delegate transport and reject unsupported wrapper shapes

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified)

**Steps:**
1. Update `transport_from_uri` to classify the effective consumer:
   `scheme_transport(effective_consumer_uri(uri)).unwrap_or(TransportId::Http)`.
   Update its doc comment to state that wrapper delegates classify by the
   effective consumer so the pipeline `SecurityPolicyLayer` `AuthContext.transport`
   matches the delegate transport.
2. In `compile_route_security_plan`:
   - Read `raw_uri = definition.from_uri()`, `effective = effective_consumer_uri(raw_uri)`.
   - Keep the depth-bound rejection: if `unwrap_delegate_uri(effective).is_some()`,
     return `CamelError::RouteError(format!("route '{route_id}': wrapper chain exceeds the maximum wrapper depth"))`.
   - Add nested-chain rejection: if `let Some(first) = unwrap_delegate_uri(raw_uri)` and
     `unwrap_delegate_uri(first).is_some()`, return
     `CamelError::RouteError(format!("route '{route_id}': {NESTED_WRAPPER_REJECTION}"))`.
   - Compute `wrapped = unwrap_delegate_uri(raw_uri).is_some()` and the three
     declaration flags (`definition.security_policy_config()`,
     `definition.security_provider()`, `definition.security_authenticator()`)
     before the transport lookup.
   - When `consumer_transport_from_uri(effective)` is `None`: if `wrapped` and
     any declaration flag is set, return
     `CamelError::RouteError(format!("route '{route_id}': {WRAPPED_NON_SERVER_SECURITY_REJECTION}"))`;
     otherwise return `Ok(None)`.
   - Remove the 849 `wrapped && declared` rejection block entirely, and delete
     the now-unused `WRAPPED_SERVER_SECURITY_REJECTION` constant and the
     `assert_wrapped_rejection` helper reference path (replace remaining uses
     with `assert_wrapped_error` call sites introduced in Task 1.1).
   - Keep the rest (Public short-circuit, provider resolution, audience binding,
     capability check, plan return) unchanged.
3. Update the module/function doc comments: remove "Wrapper routes are
   rejected"; state the wrapper classification rule, the retained/added
   route-naming rejections, and that rejected shapes are never classified as
   non-server delegates.
4. Run `cargo fmt -p camel-core` and the Task 1.1 test commands; all listed
   tests must pass.

**Tests:** (executable spec)
- Every Task 1.1 test now GREEN: `cargo test -p camel-core --lib --features test-support` exits 0; the compile/staging success tests return `Ok`, the reject tests return `Err` with their exact route-naming fragments, `transport_from_uri` returns `Ws` for wrapped ws/wss.
- `cargo test -p camel-core --test embedding_dispatch_auth_test` exits 0 (both new wrapped-entry-point tests and all retained public-entry-point tests).
- Existing guards remain GREEN: `cargo test -p camel-core --lib --features test-support compile_route_security` and `bind_key`; expected PASS.

**Acceptance:**
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo test -p camel-core --test embedding_dispatch_auth_test` exits 0.
- `cargo test -p camel-core --lib --features test-support bind_key` exits 0.
- `rg "WRAPPED_SERVER_SECURITY_REJECTION" crates/camel-core` returns no hits.
- `cargo clippy -p camel-core --lib --all-features -- -D warnings` exits 0 (or the workspace gate command).

- [x] 1.2

## camel-master

### Task 2.1: Write red-first camel-master forwarding unit tests

**Files:**
- `crates/components/camel-master/src/tests/security_forwarding.rs` (new)
- `crates/components/camel-master/src/tests.rs` (modified — add `#[cfg(test)] mod security_forwarding;` alongside the other test modules)

**Steps:**
1. Create `security_forwarding.rs` with `use super::*;` and the needed explicit
   imports (`camel_api::security_policy::{AccessMode, AuthContext,
   AuthorizationDecision, Principal, RouteSecurityPlan, SecurityPolicy,
   TransportId}`, `camel_component_api::SecurityContext`,
   `std::sync::{Arc, Mutex}`).
   Define a recording delegate fixture:
   - `#[derive(Clone, Debug, PartialEq)] struct RecordedContext { access_mode: Option<String>, transport: Option<TransportId>, has_policy: bool }`
     derived from a captured `SecurityContext` (`access_mode` =
     `plan.as_ref().map(|p| format!("{:?}", p.access_mode))`, `transport` =
     `plan.as_ref().map(|p| p.transport)`, `has_policy = ctx.policy.is_some()`).
   - Implement `impl From<&SecurityContext> for RecordedContext` (maps
     `plan.access_mode`, `plan.transport`, `policy.is_some()`); implement
     `Component for RecordingSecurityDelegateComponent` (scheme `"record"`,
     `create_endpoint` builds `RecordingSecurityDelegateEndpoint`),
     `Endpoint for RecordingSecurityDelegateEndpoint` (`uri` returns
     `"record:delegate"`, `create_consumer` appends a default
     `DelegateRecord` to `records` and takes the ordinal BEFORE returning the
     consumer, `create_producer` returns
     `Err(CamelError::EndpointCreationFailed("not used".into()))`), and
     `Consumer for RecordingSecurityDelegateConsumer`.
   - Shared per-delegate record type:
     `#[derive(Default)] struct DelegateRecord { events: Vec<String>, setter_context: Option<RecordedContext>, start_context: Option<RecordedContext> }`
     held as `Arc<Mutex<Vec<DelegateRecord>>>`; each created consumer gets
     its ordinal from `create_consumer_calls.fetch_add(1) + 1` (after pushing
     its default `DelegateRecord`, so `records[ordinal - 1]` always exists).
     Also shared `Arc<AtomicUsize>` `create_consumer_calls`,
     `set_context_calls`, `start_calls`, and a
     `Mutex<Option<usize>>` `fail_first_start_remaining` knob (1 = first start
     returns `Err(CamelError::Io("transient".into()))`).
   - Consumer fields include `context: Option<SecurityContext>` and its
     `ordinal`. `Consumer::set_security_context` stores `Some(ctx.clone())`,
     increments `set_context_calls`, pushes `"set-context"` on
     `records[ordinal-1].events`, and sets
     `records[ordinal-1].setter_context = Some(RecordedContext::from(&ctx))`.
     `start` captures `records[ordinal-1].start_context = self.context.as_ref().map(RecordedContext::from)`,
     pushes `"start"`, increments `start_calls`, then returns the transient
     `CamelError::Io` if the fail knob is `Some(1)` (clearing the knob) or
     sends one exchange and waits on `context.cancelled()`.
     `Drop` first `self.context.take()` (drop the delegate-owned context
     value) and then pushes `"drop"` on `records[ordinal-1].events`; event
     membership checks use `.iter().any(|e| e == "drop")` (never
     `Vec::contains` with a `&str`).
   - Reuse the existing consumer-context and bounded-shutdown pattern from
     `src/tests/leadership_lifecycle.rs`: create
     `ConsumerContext::new(tx, cancel.clone(), "master-test-route".to_string())`,
     `master.start(ctx).await.expect("master start")`, drive events with
     `leadership.emit(...)`, and end each test with `cancel.cancel()` plus
     `tokio::time::timeout(Duration::from_secs(5), master.stop())`.
   - Helper `fn build_master_with_delegate(leadership: Arc<FakeLeadershipService>, delegate: Arc<RecordingSecurityDelegateComponent>, lock: &str) -> MasterConsumer`
     that builds `FakePlatformService::new(leadership.clone())` and calls
     `MasterConsumer::new(lock.to_string(), "record:delegate".to_string(), delegate, Arc::new(NoOpMetrics), Arc::new(platform), Duration::from_millis(500), NetworkRetryPolicy { max_attempts: 0, ..Default::default() }, Arc::new(PanicRuntimeObservability) as Arc<dyn camel_component_api::RuntimeObservability>)`.
   - Helper `fn authenticated_context() -> SecurityContext` returning
     `SecurityContext::from_plan(RouteSecurityPlan { access_mode: AccessMode::Authenticated, provider_ref: Some("idp-a".into()), transport: TransportId::Http, credential_sources: vec![], audience_binding: None })`.
   - For the probe policy in the release test, define
     `struct ProbePolicy;` with `#[async_trait] impl SecurityPolicy for ProbePolicy`
     returning `Ok(AuthorizationDecision::Granted { principal: Principal { subject: "tester".into(), issuer: "test".into(), audience: vec![], scopes: vec![], roles: vec![], claims: serde_json::Value::Null } })`.
2. Add one bounded wait helper used by every test:
   `async fn wait_until<F: Fn() -> bool>(label: &str, condition: F)` that loops
   inside `tokio::time::timeout(Duration::from_secs(5), ...)`: evaluates
   `condition()`, breaks when true, otherwise
   `tokio::time::sleep(Duration::from_millis(5)).await`; on timeout it panics
   with `label`. The condition closure is responsible for safe lookups:
   event waits call
   `wait_until("delegate 0 start", || records.lock().expect("records lock").get(0).is_some_and(|r| r.events.iter().any(|e| e == "start")))`
   (and analogously `.get(1).is_some_and(|r| r.events.iter().any(|e| e == "drop"))`), so
   a zero-record slice never blocks the no-leadership test; the tick wait uses
   `wait_until("two supervision ticks", || master.observability.tick_arm_seq.load(Ordering::Relaxed) >= 2)`.
   No test indexes `records[i]` without `.get(i)`. Every "wait for start/drop"
   sentence below uses this `wait_until` helper.
3. Implement the tests:
   - `delegate_receives_context_before_start`: build master; call
     `master.set_security_context(authenticated_context())`;
     `master.start(consumer_ctx)`; `leadership.emit(StartedLeading)`; wait via
     `wait_until` for delegate 0 start; assert
     `records[0].events == ["set-context".to_string(), "start".to_string()]`,
     `records[0].setter_context == Some(RecordedContext { access_mode: Some("Authenticated".to_string()), transport: Some(TransportId::Http), has_policy: false })`,
     and `set_context_calls == 1`.
   - `delegate_without_context_has_no_setter_call`: same without
     `set_security_context`; emit `StartedLeading`; wait for delegate 0 start;
     assert `set_context_calls == 0`,
     `records[0].events == vec!["start".to_string()]`, and
     `records[0].start_context == None` (proves the delegate started with no
     context).
   - `no_delegate_created_before_leadership`: build master; call
     `master.set_security_context(authenticated_context())` BEFORE `start`
     (so eager creation triggered by a stored context would be caught);
     `start`; wait via `wait_until` for
     `master.observability.tick_arm_seq.load(Ordering::Relaxed) >= 2`; assert
     `create_consumer_calls == 0` and `set_context_calls == 0`; then emit
     `StartedLeading`, wait for delegate 0 start, and assert its events are
     `["set-context", "start"]` (context present, setter before start).
   - `failover_creates_fresh_delegate_with_context`: set context; start; emit
     `StartedLeading`; wait for delegate 0 start; emit `StoppedLeading`; wait
     for delegate 0 `"drop"`; emit `StartedLeading` again; wait for delegate 1
     start; assert two delegate consumers created,
     `records[0].events == ["set-context", "start", "drop"]`,
     `records[1].events == ["set-context", "start"]` (as owned `String`s),
     both `start_context` equal the authenticated `RecordedContext`, and
     `set_context_calls == 2`.
   - `transient_failure_retry_receives_context`: first start returns
     `CamelError::Io` once (knob `Some(1)`); set context; start; emit
     `StartedLeading`; wait for delegate 1 start; assert
     `records[0].events == ["set-context", "start", "drop"]`,
     `records[1].events == ["set-context", "start"]`, both `start_context` are
     `Some(RecordedContext { access_mode: Some("Authenticated".to_string()), transport: Some(TransportId::Http), has_policy: false })`;
     assert `set_context_calls == 2`.
   - `epoch_replacement_delegate_receives_context`: set context; start; emit
     `StartedLeading`; wait for delegate 0 start; bump
     `leadership.leader_epoch()` (e.g. `store(2, SeqCst)`); wait for delegate 1
     start; assert `records[1].events == ["set-context", "start"]` and
     `records[1].start_context == Some(authenticated RecordedContext)`.
   - `stopped_delegate_releases_context_value`: create a probe policy
     `struct ProbePolicy;` implementing `SecurityPolicy`; `let policy: Arc<dyn SecurityPolicy> = Arc::new(ProbePolicy);`
     `let sec = SecurityContext::from_arc(Arc::clone(&policy));`; the test
     holds `policy` only, so `Arc::strong_count(&policy) == 1` before setup.
     `master.set_security_context(sec)` → 2; `master.start(ctx)` → 3 (the
     reconciliation context clone); emit `StartedLeading` and wait for
     delegate 0 start → 4 while the delegate retains its owned context; emit
     `StoppedLeading` and wait for delegate 0 `"drop"` (the fixture `Drop`
     drops its `context` before recording `"drop"`) → 3 (delegate's one
     reference released, master's stored + reconciliation copies remain);
     call `master.stop()` (bounded timeout) → 2 (reconciliation copy
     released; test + `master.security_context` remain). Assert each count at
     its stage with owned-string comparisons.
4. Register the module in `src/tests.rs`.
5. Run `cargo test -p camel-master security_forwarding` BEFORE any production
   change. Production must stay untouched; the tests must COMPILE against the
   existing `Consumer::set_security_context` trait method (default no-op). The
   baseline is assertion failures only: context/order/failover/retry/epoch and
   release tests fail (setter count 0 or starts with no context; release test
   count mismatch); `delegate_without_context_has_no_setter_call` is a GREEN
   guard; `no_delegate_created_before_leadership` is RED on the base because
   its pre-leadership assertions pass but its final setter-before-start
   assertion fails against the inherited no-op setter. Record this split.

**Tests:** (executable spec)
- `delegate_receives_context_before_start` — master with set context; StartedLeading → delegate start → `records[0].events == ["set-context", "start"]`, `setter_context`/`start_context` Authenticated/Http, setter count 1; command `cargo test -p camel-master security_forwarding::delegate_receives_context_before_start`; expected RED before Task 2.2 (assertion failure, compiles).
- `delegate_without_context_has_no_setter_call` — master with no context; StartedLeading → start → setter count 0, `start_context == None`; expected GREEN guard.
- `no_delegate_created_before_leadership` — master with context set before start; wait `tick_arm_seq >= 2` → create count 0, setter count 0; then StartedLeading → delegate 0 events `["set-context","start"]`; expected RED before Task 2.2 (final setter-before-start assertion fails on base; pre-leadership assertions pass).
- `failover_creates_fresh_delegate_with_context` — StartedLeading/StoppedLeading/StartedLeading → per-delegate `["set-context","start","drop"]` then `["set-context","start"]`, both start contexts equal; expected RED before Task 2.2.
- `transient_failure_retry_receives_context` — first start transient Io error → second delegate records `["set-context","start"]` with context; expected RED before Task 2.2.
- `epoch_replacement_delegate_receives_context` — epoch bump re-dispatch → wait second delegate start → second records `["set-context","start"]` with context; expected RED before Task 2.2.
- `stopped_delegate_releases_context_value` — probe policy Arc strong count 1 → 2 (set) → 3 (start) → 4 (delegate active) → 3 (delegate drop) → 2 (master.stop); expected RED before Task 2.2.

**Acceptance:**
- All listed tests exist and compile; baseline run shows expected RED/GREEN split (no production code changed): `delegate_without_context_has_no_setter_call` GREEN, all others RED including `no_delegate_created_before_leadership`.
- `cargo test -p camel-master security_forwarding` runs.

- [x] 2.1

### Task 2.2: Store and forward the SecurityContext to every delegate consumer created on leadership gain

**Files:**
- `crates/components/camel-master/src/consumer.rs` (modified)
- `crates/components/camel-master/src/supervision.rs` (modified)
- `crates/components/camel-master/src/leadership.rs` (modified)

**Steps:**
1. In `consumer.rs`, add
   `pub(crate) security_context: Option<camel_component_api::SecurityContext>`
   to `MasterConsumer`; initialize `None` in `MasterConsumer::new`.
2. In `supervision.rs`, implement on `impl Consumer for MasterConsumer`:
   `fn set_security_context(&mut self, ctx: camel_component_api::SecurityContext) { self.security_context = Some(ctx); }`.
   In `start()`, capture `let security_context = self.security_context.clone();`
   before `tokio::spawn` and add `security_context` to the `ReconcileContext`
   literal.
3. In `leadership.rs`, add
   `pub(crate) security_context: Option<camel_component_api::SecurityContext>`
   to `ReconcileContext`. In `reconcile_event` `StartedLeading`, immediately
   after `let mut consumer = match endpoint.create_consumer(Arc::clone(&ctx.runtime))` succeeds and
   before `spawn_epoch_bridge`/`tokio::spawn`, add:
   `if let Some(sec) = ctx.security_context.as_ref() { consumer.set_security_context(sec.clone()); }`.
   Do not mutate or take the stored context. Keep the existing single
   delegate-creation path (retry/epoch re-dispatch reuse it).
4. Run `cargo fmt -p camel-master` and `cargo test -p camel-master`.

**Tests:** (executable spec)
- All Task 2.1 tests become GREEN: `cargo test -p camel-master security_forwarding` exits 0; setter precedes start on gain, transient retry, failover, and epoch replacement; no setter without a context; no delegate before leadership; stopped delegate releases its context value (strong count 4 active → 3 after delegate drop → 2 after `master.stop()`).
- Existing camel-master suite stays GREEN: `cargo test -p camel-master` exits 0.

**Acceptance:**
- `cargo test -p camel-master` exits 0.
- `cargo clippy -p camel-master --all-targets -- -D warnings` exits 0.
- No public API type change; only crate-private fields/methods.

- [x] 2.2

## camel-test

### Task 3.1: Add real-HTTP-delegate E2E forwarding tests

**Files:**
- `crates/camel-test/tests/master_wrapped_security_test.rs` (modified)

**Steps:**
1. Keep the existing `loopback_master_http_public_delegate_serves_after_leadership`
   test. Add shared helpers: a `CamelContext` builder mirroring the existing
   test (NoopPlatformService, MasterBundle::from_toml(empty), HttpComponent,
   LogComponent, staged listener via `support::stage_http_listener("127.0.0.1")`),
   register a retained `let mock = camel_component_mock::MockComponent::new(); ctx.register_component(mock.clone());`
   per test, and after `ctx.start()` resolve
   `let inbox = mock.get_endpoint("result").expect("result mock endpoint");`
   (`camel_component_mock::MockComponent::get_endpoint` returns
   `Option<Arc<MockEndpointInner>>`). Add a `bounded_first_response` helper
   taking the inbox: it sends a request inside a `tokio::time::timeout` of
   5 seconds in a loop retrying only `Err(reqwest::Error)` connection errors
   and `Ok(resp)` where `resp.status() == 404` and
   `inbox.received_count().await == 0`; returns the first other response
   immediately (so an unexpected 200/403/401 is asserted, not retried). All
   mock counts are awaited (`received_count().await`), never synchronous.
2. Route bodies: `.route_id` with the concrete ids
   `master-wrap-sec-auth`, `master-wrap-sec-deny`, `master-wrap-sec-grant`;
   `.set_body(Value::String("ok".into()))`,
   `.set_header("CamelHttpResponseCode", Value::Number(200.into()))`,
   `.to("mock:result".to_string())`; build the route from the concrete URI
   `format!("master:wrapsec-auth:http://127.0.0.1:{port}/x")` for the auth
   tests, and the same shape with locks `wrapsec-deny` / `wrapsec-grant` for
   the policy tests.
3. Fixture: `SecurityConfigFixture::single_static_provider("idp-e2e")`;
   valid credential header `Authorization: Bearer test-token-idp-e2e`; fixture
   principal role `test-role`; registry `Arc::new(fixture.providers())`; look
   up the provider entry with `registry.resolve("idp-e2e")` and its
   `Arc<dyn TokenAuthenticator>` as in `kernel_fail_closed_test.rs`.
4. Add tests:
   - `wrapped_master_http_authenticated_rejects_missing_credential`: route with
     `.security_authenticator(Arc::clone(&entry.authenticator))` and
     `.provider_registry(Arc::clone(&registry))` (no `security_policy`);
     after `ctx.start()`, send GET with no Authorization via the bounded loop;
     assert status 401 and `inbox.received_count().await == 0`.
   - `wrapped_master_http_authenticated_accepts_valid_credential`: same route
     config; send GET with `Authorization: Bearer test-token-idp-e2e`; assert
     status 200, body contains `"ok"`, `inbox.received_count().await == 1`.
   - `wrapped_master_http_authorized_denies_principal`: route with
     `SecurityPolicyConfig::new(RolePolicy::new(vec!["admin".to_string()], true))`
     `.with_credential_sources(vec![CredentialSource::AuthorizationHeader])`,
     `.security_authenticator(Arc::clone(&entry.authenticator))`,
     `.provider_registry(Arc::clone(&registry))`; send valid fixture token;
     assert status 403 and `inbox.received_count().await == 0`.
   - `wrapped_master_http_authorized_serves_granted_principal`: same with
     `RolePolicy::new(vec!["test-role".to_string()], true)`; send valid token;
     assert status 200, body contains `"ok"`, `inbox.received_count().await == 1`.
5. Bound the ENTIRE retry loop with ONE five-second deadline:
   `tokio::time::timeout(Duration::from_secs(5), async { loop { ... } })` around
   the whole loop (not a per-attempt timeout), so repeated connection failures
   and pre-registration 404s cannot accumulate unbounded time and a stalled
   send or body read is cancelled by the outer deadline. Inside each attempt
   build a fresh request from the URL + optional `Authorization` header
   (`client.get(&url)` with `.header(...)` when a token is supplied; no
   `try_clone().expect(...)`), then `match client.get(&url).header(...).send().await`
   → `Err(e)` retry if `e.is_connect()` else panic with a diagnostic naming
   the URL and error; `Ok(resp)` → read `let status = resp.status(); let body = resp.text().await.unwrap_or_else(|e| panic!("body read failed for {url}: {e}"));`
   and retry only when `status == 404 && inbox.received_count().await == 0`,
   else return `(status, body)` immediately. On outer timeout panic with a
   concrete diagnostic naming the URL and the last observed status/count.
   Every test stops the context under a 10 s timeout at the end and uses
   `Client::builder().no_proxy().redirect(Policy::none())`.
6. Red evidence: this task runs after Tasks 1.2 and 2.2, so the base RED
   result is **expected**, not recorded here. Against base `a3767a0af`
   (before Tasks 1.2/2.2) the secured routes fail at `add_route`/`ctx.start()`
   with the 849 wrapped rejection, so all four secured E2E tests are expected
   to fail before the fix. Run
   `cargo test -p camel-test --test master_wrapped_security_test` after
   implementation; it must pass.

**Tests:** (executable spec)
- `wrapped_master_http_authenticated_rejects_missing_credential` — staged loopback listener, Authenticated-only wrapped route, no credential → 401, awaited mock received_count 0; command `cargo test -p camel-test --test master_wrapped_security_test wrapped_master_http_authenticated_rejects_missing_credential`; expected PASS after Tasks 1.2+2.2 (RED on base).
- `wrapped_master_http_authenticated_accepts_valid_credential` — same route, valid fixture token → 200, body "ok", awaited count 1; expected PASS after Tasks 1.2+2.2.
- `wrapped_master_http_authorized_denies_principal` — admin-role policy, valid fixture token (role test-role) → 403, awaited count 0; expected PASS after Tasks 1.2+2.2.
- `wrapped_master_http_authorized_serves_granted_principal` — test-role policy, valid fixture token → 200, body "ok", awaited count 1; expected PASS after Tasks 1.2+2.2.
- `loopback_master_http_public_delegate_serves_after_leadership` — retained; expected PASS throughout.
- Command: `cargo test -p camel-test --test master_wrapped_security_test` exits 0.

**Acceptance:**
- All five tests pass in `cargo test -p camel-test --test master_wrapped_security_test`.
- No `sleep` in the new tests; no free-port helpers; every wait bounded by `tokio::time::timeout`; requests disable proxy and redirects; all mock counts awaited.
- The existing public loopback guard is unchanged in intent and passes.

- [x] 3.1

## docs

### Task 4.1: Record the forwarding design in ADR-0061, master docs, and camel-master CONTEXT

**Files:**
- `docs/adr/0061-unified-transport-auth.md` (modified — add amendment section)
- `docs/src/components/master.md` (modified — "Wrapped server security" section)
- `crates/components/camel-master/CONTEXT.md` (new)

**Steps:**
1. Load the `ste-writing` skill and apply ASD-STE100 rules to all prose edits.
2. Append a second amendment section at the top of `docs/adr/0061-unified-transport-auth.md`
   after the existing `## Amendment (rc-f79u, 2026-08-23)` section, in the same
   style: heading `## Amendment (rc-c19md, 2026-12-31): master wrapper classifies by delegate transport and forwards security context`.
   Record: (a) a single `master:` wrapper contributes no transport policy; the
   plan is classified by the effective delegate transport (`http`/`https`,
   `ws`/`wss`, `grpc`, `mcp`, `wasm`); `Authenticated`/`Authorized` wrapped
   server routes compile when provider resolution succeeds and credential
   sources are supported by the delegate transport; `transport_from_uri`
   unwraps so the pipeline policy layer sees the delegate transport;
   (b) `MasterConsumer` stores the `SecurityContext` from
   `Consumer::set_security_context` and applies a clone to every delegate
   consumer created on an observed leadership gain (including retry and epoch
   replacement), before the delegate starts; no delegate before leadership;
   each delegate owns its context value and drops it on exit; shared `Arc`
   policy/registry dependencies are shared by design;
   (c) the per-bind exposure gate stays keyed on the delegate listener
   authority for HTTP(S)/WS(S)/gRPC delegates (sibling aggregation includes
   wrapped and unwrapped routes), while `mcp:`/`wasm:` keep component-owned
   gates; (d) this supersedes the 849 fail-closed note that rejected wrapped
   server security declarations at route load; nested wrapper chains,
   over-depth chains, and security declarations over non-server delegates stay
   route-naming load errors.
3. Rewrite the `### Wrapped server security` section of
   `docs/src/components/master.md` in STE prose: wrapped server delegates
   receive the route security context on leadership gain, so `Authenticated`
   and `Authorized` policies apply at the delegate boundary; a non-loopback
   wrapped delegate bind that serves a `Public` route still needs
   `allow_public_exposure` for that delegate bind; nested wrapper chains,
   over-depth chains, and security declarations over non-server delegates fail
   at route load naming the route. Do not claim a released version; the change
   targets rc.4/next.
4. Create `crates/components/camel-master/CONTEXT.md` with the component
   context: the Master term/contract (leader-gated delegate consumer,
   `x-camel-leader-epoch` fencing token per ADR-0035, no delegate before
   leadership, drain-on-loss, security-context forwarding per ADR-0061,
   delegate-URI binding for exposure), using only existing cited paths/symbols
   (no line-number references) so `lint-context-citations` passes. Update the
   `docs/src/components/master.md` reference link only if the new file path is
   cited.
5. Run the doc checks: `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`,
   and `cd docs && mdbook build` / `mdbook test` (inside the nix shell).

**Tests:** (executable spec)
- `cargo xtask lint-context-citations` — all CONTEXT/ADR citations resolve → exit 0.
- `cargo xtask lint-doc-links` — docs links resolve → exit 0.
- `cd docs && mdbook build` and `cd docs && mdbook test` — exit 0.
- `rg -n "not supported yet|fails at route load" docs/src/components/master.md` — no stale 849 wording remains (only the still-unsupported shapes are described as load errors).

**Acceptance:**
- ADR-0061 amendment section is present with the four recorded decisions and the supersession statement.
- `docs/src/components/master.md` states forwarding, delegate-bind exposure gate (qualified to HTTP(S)/WS(S)/gRPC), and retained rejections.
- `crates/components/camel-master/CONTEXT.md` exists and passes `cargo xtask lint-context-citations`.
- `cargo xtask lint-doc-links` exits 0; mdbook build/test exit 0.
- No claim that a released version contains the fix.

- [x] 4.1

## Verification

### Task 5.1: Run the full local gate sweep and record every exit code

**Files:**
- No file edits. Record the command/exit-code table for the park report.

**Steps:**
1. Run from the worktree `/home/shared/rust-camel-worktrees/master-security-forwarding`
   with `CARGO_TARGET_DIR=/home/shared/tmp/master-security-forwarding/target`
   and `TMPDIR=/home/shared/tmp`; wrap with `nix develop -c` only when
   `$IN_NIX_SHELL` is unset. Run each command separately and record exit code:
   `cargo fmt --check --all`; `cargo build --workspace`;
   `cargo test -p camel-master`;
   `cargo test -p camel-core --lib --features test-support`;
   `cargo test -p camel-core --test embedding_dispatch_auth_test`;
   `cargo test -p camel-test --test master_wrapped_security_test`;
   `cargo clippy -p camel-master -p camel-core --all-targets -- -D warnings`;
   `cargo test --workspace --lib`;
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`;
   `openspec validate master-security-forwarding --type change --json`.
2. Run `bash scripts/gates-local.sh` inside a Nix shell. Preferred: run it
   in the foreground with a large timeout
   (`nix develop -c bash scripts/gates-local.sh`, or bare
   `bash scripts/gates-local.sh` when `$IN_NIX_SHELL` is set) so its exit
   code is read in-turn. If a transient unit is used instead, it MUST enter
   the Nix shell and block for the result:
   `systemd-run --user --unit=gates-master-security-forwarding --collect --wait --pipe --property=WorkingDirectory=/home/shared/rust-camel-worktrees/master-security-forwarding --setenv=CARGO_TARGET_DIR=/home/shared/tmp/master-security-forwarding/target --setenv=TMPDIR=/home/shared/tmp nix develop -c bash scripts/gates-local.sh`
   (`--wait --pipe` makes `systemd-run` return the gate's exit status and
   keeps the unit until completion; do not use `--collect` without `--wait`).
   The gate must exit 0. Enumerate N/A and default-skipped gates (docker
   lanes, network/doc-toolchain gates) in the report; touched-crate lanes
   (`camel-core`, `camel-master`, `camel-test` rows) must pass.
3. Delete target directories at park per mission order (after recording
   disk evidence).

**Tests:** (executable spec)
- All commands in steps 1-2 exit 0; table recorded with each exit code; any N/A gate explicitly named with the reason.

**Acceptance:**
- `cargo fmt --check --all` exits 0.
- `cargo build --workspace` exits 0.
- `cargo test -p camel-master` exits 0.
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo test -p camel-core --test embedding_dispatch_auth_test` exits 0.
- `cargo test -p camel-test --test master_wrapped_security_test` exits 0.
- `cargo clippy -p camel-master -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo test --workspace --lib` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `openspec validate master-security-forwarding --type change --json` exits 0 with `valid: true`.
- `bash scripts/gates-local.sh` exits 0 (foreground, or transient systemd unit polled in-turn); N/A/default-skips enumerated.

- [x] 5.1
