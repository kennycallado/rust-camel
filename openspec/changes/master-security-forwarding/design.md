# Design: master-security-forwarding

## Approach

Lift the 849 stopgap and complete the two halves it deferred: classify the
route security plan by the delegate transport, and forward the route's
security context from `MasterConsumer` to every delegate consumer it creates
on leadership gain.

### Probe evidence (code facts at base `a3767a0af`, plus prior 849 probe)

- 849 fail-closed location: `crates/camel-core/src/lifecycle/adapters/route_security.rs`
  (`compile_route_security_plan`): `effective = effective_consumer_uri(raw_uri)`,
  `wrapped = effective != raw_uri`, then after the depth check and transport
  resolution the rejection at `if wrapped && (policy.is_some() ||
  declared_provider.is_some() || authenticator.is_some())` returns
  `CamelError::RouteError("route '{route_id}': {WRAPPED_SERVER_SECURITY_REJECTION}")`.
  `WRAPPED_SERVER_SECURITY_REJECTION` = "security forwarding to a wrapped
  server delegate is not supported". Tests: `route_compiler_ext_tests.rs`
  (`wrapped_http_authenticated_only_rejected_naming_route`,
  `wrapped_http_provider_only_rejected_with_resolvable_provider`,
  `wrapped_http_policy_rejected_naming_route`,
  `embedding_compile_entry_points_reject_wrapped_http_security`,
  `staging_rejects_wrapped_http_{authenticated,provider_only,policy}_naming_route`,
  `over_depth_wrapper_chain_rejected`), plus
  `camel-test/tests/master_wrapped_security_test.rs` (public loopback guard).
  The 849 probe recorded that before 849 an Authenticated wrapped route served
  200 without a credential.
- Delegate creation trace (`camel-master`): `MasterConsumer::start`
  (`supervision.rs:47`) captures fields and spawns one leadership task.
  `reconcile_event` (`leadership.rs:334`) `StartedLeading` is the ONLY path
  that creates a delegate consumer: it stops an existing Active delegate
  (`stop_delegate_classified` → `stop_delegate`, which cancels/awaits/aborts
  the delegate task, drains the epoch bridge, sets `DelegateState::Inactive`),
  creates the delegate endpoint (`:409`), creates the consumer (`:435`),
  spawns the epoch bridge, builds a synthetic `ConsumerContext` (`:481`) and
  spawns the task that runs `consumer.start(delegate_ctx)` then
  `supervise_background` and `consumer.stop()` (`:487`). `StoppedLeading`
  (`:515`) stops the delegate. The retry tick (`supervision.rs:190`) may
  re-dispatch `StartedLeading` for a stale epoch/finished handle/acquisition;
  it re-enters the same single creation path. No shadow delegate is created:
  non-leaders stay `DelegateState::Inactive` and never start a consumer.
- `set_security_context` wiring: `route_controller_trait.rs:99`
  `deliver_security_context` (called on start `:383` and resume `:1016`)
  delivers a context with policy+credential sources+providers+plan, or a
  plan-only context with providers. `MasterConsumer` currently inherits the
  no-op default (`camel-component-api/src/consumer.rs:694`), so the context is
  dropped at the wrapper. Delegate transports consume it: http captures
  plan+providers and requires both (`crates/components/camel-http/src/lib.rs`
  `HttpConsumer::set_security_context` at `:2583` and `HttpKernelAuth` at
  `:2003-2020`), ws stores `Option<SecurityContext>` (`camel-ws/src/lib.rs:3140`),
  grpc stores it (`camel-component-grpc/src/consumer.rs:955`), mcp stores it
  (`camel-component-mcp/src/consumer.rs:484`), wasm stores plan+kernel
  (`camel-component-wasm/src/source_consumer.rs:463`).
- Delegatable server transports classified by `consumer_transport_from_uri` on
  the effective URI: `http`/`https` → Http, `ws`/`wss` → Ws, `grpc` → Grpc,
  `mcp` → Mcp, `wasm` → Wasm. Classification is proven for all five schemes;
  end-to-end runtime delegation is proven only for `http` in the E2E tests
  (ws/grpc/mcp/wasm delegate endpoint creation under `MasterDelegateContext`
  was not probed). Non-server delegates (`timer`, `cron`, `seda`, `direct`,
  `mock`, …) have no transport and compile no plan today.
- 849 exposure-gate wiring: `bind_key_from_uri`
  (`route_controller_trait.rs:54`) already unwraps via `effective_consumer_uri`
  and keys http/https/ws/wss/grpc on the delegate authority; used in start
  (`:301`), resume (`:973`), `plans_for_bind`, `bind_is_running`, and
  late-registration. mcp/wasm keep component-owned gates. No change needed
  beyond keeping it.
- Nested wrapper probe: `MasterDelegateContext::resolve_component`
  (`camel-master/src/endpoint.rs:89`) resolves only the immediate delegate
  component. For `master:outer:master:inner:http://…` the inner
  `MasterComponent::create_endpoint` asks that context for `http` and gets
  `None` (`ComponentNotFound`), so a chain with more than one wrapper layer
  cannot materialize a delegate at leadership gain. It is an ambiguous,
  unsupported wrapper shape.

### Classification rule (wrapper adds no transport policy)

`compile_route_security_plan` keeps `effective_consumer_uri` depth-bounded
unwrap and classifies with the delegate's transport. The `master:` wrapper
contributes no transport policy; the plan is exactly what the delegate URI
would compile, with `transport` = delegate transport and credential-source
capability checked against it. Rules:

1. Wrapper chain still wrapped after `MAX_WRAPPER_DEPTH` → route-naming error
   (retained).
2. Wrapper chain with more than one wrapper layer → route-naming error
   (new explicit rejection; unsupported nested chain, probe above).
3. Effective delegate is a server transport → classify as unwrapped:
   declarations compile `Authenticated`/`Authorized` when provider resolution
   succeeds and credential sources are supported by the delegate transport;
   none → `Public`; provider resolution and credential capability unchanged.
4. Effective delegate is not a server transport (generator) and the route
   declares security → route-naming error (new explicit rejection: no
   transport boundary can receive a forwarded context or enforce the
   declaration). No declaration → `Ok(None)`, matching an unwrapped non-server
   route (existing unsecured generators keep working).

Rejected shapes (rules 1, 2, 4) are evaluated before the non-server `Ok(None)`
short-circuit, so they are never classified as non-server delegates.
`transport_from_uri` also unwraps so the pipeline `SecurityPolicyLayer`
`AuthContext.transport` matches the delegate transport for wrapped routes.

### Forwarding

- `MasterConsumer` gains `security_context: Option<SecurityContext>`; the
  `Consumer::set_security_context` impl stores it.
- `start()` clones the option into `ReconcileContext`. In `reconcile_event`
  `StartedLeading`, immediately after `create_consumer` and BEFORE the
  delegate task spawns, apply
  `if let Some(sec) = &ctx.security_context { consumer.set_security_context(sec.clone()); }`.
  Each delegate owns its own `SecurityContext` value, cloned from the stored
  one; shared dependencies (`Arc` policy, provider registry) are shared by
  design. The stored context is never moved, consumed, or mutated by delegate
  creation, so failover (stop then recreate) and epoch replacement/retry
  creations each yield a fresh context value with no duplicated state. A
  stopped delegate is dropped with its task (cancel/await/abort in
  `stop_delegate`, preserving the existing drain of accepted work), releasing
  its context value. No context stored → the delegate's
  `set_security_context` is not called, matching today's behavior.
- Leadership semantics preserved: no delegate consumer is created before
  leadership is observed. A delegate is created only on an observed leadership
  gain and on retries/epoch replacement while leading. `DelegateState::Inactive`
  also covers a leader retrying creation; the "no delegate" scenario means no
  delegate before any observed leadership event. Post-loss drain of accepted
  work through the epoch bridge remains unchanged.

### Affected crates

- `camel-core`: `route_security.rs` classification and `transport_from_uri`;
  `route_compiler_ext_tests.rs` tests:
  - `wrapped_http_authenticated_only_compiles_authenticated_plan`,
    `wrapped_http_provider_only_compiles_authenticated_plan`,
    `wrapped_http_policy_compiles_authorized_plan` (compile returns plan with
    delegate transport/Http, resolved provider, no error);
  - the three existing socket-free staging tests
    (`staging_rejects_wrapped_http_authenticated_naming_route`,
    `staging_rejects_wrapped_http_provider_only_naming_route`,
    `staging_rejects_wrapped_http_policy_naming_route`) are REPLACED by
    `staging_accepts_wrapped_http_authenticated`,
    `staging_accepts_wrapped_http_provider_only`,
    `staging_accepts_wrapped_http_policy`: stub `master` component (never
    binds), `add_route` returns `Ok`, the route holds the expected compiled
    plan (Authenticated/Authorized, transport Http, provider_ref) and
    `start_route` records `plan:master:http` before `start:master`;
  - `embedding_compile_accepts_wrapped_http_security` (both entry points);
  - `wrapped_grpc_cookie_credential_source_rejected` (cookie source compile
    → `RouteError` naming route + Cookie + grpc, proving capability check uses
    delegate transport);
  - `wrapped_ws_policy_transport_is_ws` (`transport_from_uri` and compiled
    plan `transport == TransportId::Ws`, proving non-HTTP policy transport is
    not the Http fallback);
  - `wrapped_non_server_security_rejected_naming_route` policy/authenticator
    over `master:lock:timer:tick` → `RouteError` naming route;
  - `wrapped_non_server_compiles_no_plan` (no security → `Ok(None)`),
    `nested_wrapper_chain_rejected_naming_route`,
    `over_depth_wrapper_chain_rejected`;
  - retained `start_wrapped_public_nonloopback_rejected_by_exposure_gate` and
    `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`.
- `camel-master`: `consumer.rs`, `supervision.rs`, `leadership.rs` forwarding;
  new unit module `src/tests/security_forwarding.rs`:
  - `delegate_receives_context_before_start` (recording delegate asserts
    setter event precedes start event and plan/access mode present);
  - `delegate_without_context_has_no_setter_call`;
  - `no_delegate_created_before_leadership` (start consumer with no
    leadership event; `tick_arm_seq` increments on tick entry before the retry
    branch runs, so wait for a completed retry tick (`tick_arm_seq >= 2`,
    bounded timeout) before asserting `create_consumer_calls == 0` and setter
    calls == 0);
  - `failover_creates_fresh_delegate_with_context` (StartedLeading → record 1;
    StoppedLeading → delegate drop recorded; StartedLeading → record 2, both
    saw context, first consumer released);
  - `transient_failure_retry_receives_context` (recording delegate whose
    first `start` returns a retryable `CamelError::Io`; the supervision retry
    creates a second delegate; assert the second received
    `set_security_context` before its `start` and the first was released);
  - `stopped_delegate_releases_context_value` (provider-registry `Arc`
    strong-count returns to baseline after delegate drop while master's stored
    context remains);
  - `epoch_replacement_delegate_receives_context` (bumped epoch re-dispatch
    creates a new delegate that receives context).
- `camel-test`: `tests/master_wrapped_security_test.rs` E2E tests (real HTTP
  delegate, staged listener, no sleeps/free ports):
  - fixture: `SecurityConfigFixture::single_static_provider("idp-e2e")`
    (valid credential `Bearer test-token-idp-e2e`, principal role
    `test-role`), `NoopPlatformService`, `MasterBundle`, `HttpComponent`,
    `LogComponent`, route body ending in `mock:result`;
  - readiness is the test request itself: send the request in a bounded
    `tokio::time::timeout` loop that retries only connection errors and
    pre-registration 404 responses (the HTTP server can serve 404 before the
    route path is registered) unless the mock inbox count is already non-zero;
    the first response that is not a connection error nor a zero-execution 404
    is asserted immediately as 401/403/200; route execution count is the mock
    inbox `received_count()` measured after that response (no extra probe
    request can reach the body);
  - `wrapped_master_http_authenticated_rejects_missing_credential`
    (Authenticated-only: authenticator + registry, no policy; request with no
    Authorization → 401, body count 0);
  - `wrapped_master_http_authenticated_accepts_valid_credential` (same route,
    `Authorization: Bearer test-token-idp-e2e` → 200, body count 1);
  - `wrapped_master_http_authorized_denies_principal` (policy
    `RolePolicy::new(["admin"], true)` over the fixture provider; valid
    fixture token → 403, body count 0);
  - `wrapped_master_http_authorized_serves_granted_principal` (policy
    `RolePolicy::new(["test-role"], true)` over the fixture provider; valid
    fixture token → 200, body count 1);
  - existing `loopback_master_http_public_delegate_serves_after_leadership`
    retained.
- `docs/adr/0061-unified-transport-auth.md`: addendum.
- `crates/components/camel-master/CONTEXT.md` (create; no file exists today),
  `docs/src/components/master.md`.

### Architecture boundaries

Plan compilation stays in the Runtime (camel-core) control plane before any
listener binds (ADR-0061, ADR-0032). `camel-master` only transports an
already-compiled `SecurityContext` value from the controller to the delegate
consumer; it never constructs plans, providers, or principals. Transport
authentication remains at the delegate boundary (ADR-0061 Rule 1). No
`camel-api` or `camel-component-api` change is required.

## Alternatives considered

- Keep the 849 rejection for `Authorized` only: rejected — forwarding now
  exists and the wrapper has no transport-specific policy to apply.
- Forward the context via a delegate-side global/registry: rejected — state
  would leak across failover and break generation isolation; the existing
  `Consumer::set_security_context` contract already carries it per delegate.
- Support nested wrapper chains: rejected — the immediate-delegate component
  context cannot resolve the inner wrapper's delegate; compile-time rejection
  is fail-closed with a route-naming error.
