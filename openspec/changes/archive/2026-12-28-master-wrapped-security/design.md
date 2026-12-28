# Design: master-wrapped-security

## Approach

Confirm the red behavior, then close the three gaps at compilation and bind
classification. No new security-context forwarding is implemented.

### Probe evidence (pre-fix, main `f146c500f`)

Exact code paths:

- `crates/camel-core/src/lifecycle/adapters/route_security.rs:219-225`:
  `compile_route_security_plan` passes `definition.from_uri()` unchanged to
  `consumer_transport_from_uri` → `scheme_transport`, whose match at `:35-42`
  has no `master` arm, so `master:lock:http://…` returns `Ok(None)`.
- `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:94-126`
  `deliver_security_context` delivers nothing when both plan and policy are
  absent; `MasterConsumer` (`crates/components/camel-master/src/supervision.rs`)
  inherits the no-op `set_security_context`
  (`crates/components/camel-component-api/src/consumer.rs:694`).
- `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs:53-57`
  `bind_key_from_uri` splits the scheme and matches only
  `http/https/ws/wss/grpc`; `master:` returns `None`, so the start/resume
  gate at `:281-291` / `:953-963` and the sibling aggregation in
  `route_controller.rs:426-455` skip wrapped routes.
- `docs/src/components/master.md:35` documents `delegate-uri` as any
  consumer Component, including `http:`.

Red probe (temporary test in `crates/camel-test/tests`, not committed,
deleted after the probe; run on `f146c500f`):

- `master:probelock:http://127.0.0.1:<staged-port>/x` with
  `security_authenticator` + provider registry (Authenticated-only, no
  policy): `ctx.start()` succeeded and an unauthenticated HTTP GET returned
  `200 OK` with body `"ok"` (`PROBE STATUS = 200 OK`).
- `master:probelock:http://0.0.0.0:<staged-port>/x` with no security and no
  acknowledgment: `ctx.start()` returned `Ok(())` (exposure gate skipped).

### Fix (fail-closed, small)

1. `route_security.rs`
   - Expose the existing wrapper helper `effective_consumer_uri` as
     `pub(crate)` (it already mirrors `MasterUriConfig::parse`, handles
     nested wrappers, and bounds depth at `MAX_WRAPPER_DEPTH`).
   - In `compile_route_security_plan`: compute
     `effective = effective_consumer_uri(definition.from_uri())` and classify
     with `consumer_transport_from_uri(effective)`. Detect a wrapper by
     `effective != definition.from_uri()`.
   - Depth-bound decision: when `effective_consumer_uri` stops at
     `MAX_WRAPPER_DEPTH` and the result is still a wrapper
     (`unwrap_delegate_uri(effective).is_some()`), compilation rejects the
     route with `CamelError::RouteError` naming the route. A still-wrapped URI
     is not a classified non-server delegate: the master endpoint resolves
     only the immediate delegate scheme (`MasterDelegateContext::
     resolve_component` matches that one component), so a still-wrapped
     chain is an unresolved delegate rather than a valid non-server consumer.
     Rejecting it at compile time fails closed with a route-naming error
     instead of deferring to an unresolved-delegate failure at endpoint
     creation. `route_is_http_consumer` keeps its strict terminal-scheme
     behavior (over-depth chains stay non-HTTP there).
   - If a wrapper wraps a server transport and the route declares ANY
     security (`security_policy`, `security_provider`, or
     `security_authenticator`), return `CamelError::RouteError` naming the
     route and explaining that security forwarding to a wrapped server
     delegate is not supported (fail-closed), before provider resolution.
     Both the managed staging path (`DefaultRouteController::add_route` /
     `build_managed_route`) and the public embedding compile entry points
     (`compile_route_definition`, `compile_route_definition_with_generation`)
     call this classifier and therefore reject identically.
   - Wrapped server route with no security declaration compiles the existing
     `Public` plan with the delegate `TransportId` (single code path with
     ordinary server routes).
   - Non-server effective consumers (e.g. `master:lock:timer:tick`) keep
     `Ok(None)`. Ordinary (unwrapped) routes keep identical classification.
2. `route_controller_trait.rs`
   - `bind_key_from_uri` calls `effective_consumer_uri(uri)` before parsing
     scheme/authority, so the start/resume gate, `plans_for_bind`,
     `bind_is_running`, and late-registration gate all key wrapped routes on
     the delegate bind. `mcp:` and `wasm:` remain out of this keying (their
     component-owned gates handle them).
3. `docs/src/components/master.md`
   - Add a short fail-closed note under Consumer/URI: wrapped server
     transports that declare security are rejected at route load until
     forwarding lands; non-loopback wrapped public binds need
     `allow_public_exposure`.

### Tests (red first)

Exact regression matrix (test function name → fixture → action → assertion):

camel-core `route_compiler_ext_tests.rs` plan-compilation tests (these use
`StubAuth` and `providers`, which are defined in that module):

- `wrapped_http_authenticated_only_rejected_naming_route` — fixture
  `RouteDefinition::new("master:lock:http://127.0.0.1:0/x", vec![])
  .with_route_id("wrapped-auth")
  .with_security_authenticator(Arc::new(StubAuth))
  .with_provider_registry(Arc::new(providers(1, None)))`; act
  `compile_route_security_plan`; assert `Err(RouteError)` message contains
  `wrapped-auth` and the wrapper rejection wording.
- `wrapped_http_provider_only_rejected_with_resolvable_provider` — fixture
  same URI, `.with_route_id("wrapped-provider")
  .with_security_provider("idp-a")
  .with_provider_registry(Arc::new(providers(1, None)))`
  (`providers(1, None)` registers `idp-a`); act compile; assert `Err` naming
  `wrapped-provider`.
- `wrapped_http_policy_rejected_naming_route` — fixture policy config +
  provider registry; assert `Err` naming `wrapped-policy`.
- `wrapped_http_no_security_compiles_public_http_plan` — fixture same URI no
  security; act compile; assert `Ok(Some(plan))` with
  `AccessMode::Public`, `provider_ref == None`, `TransportId::Http`.
- `wrapped_non_server_compiles_no_plan` — fixture
  `master:lock:timer:tick?period=1000`; assert `Ok(None)`.
- `over_depth_wrapper_chain_rejected` — fixture URI with
  `MAX_WRAPPER_DEPTH + 1` `master:lock:` prefixes around
  `http://127.0.0.1:0/x`; assert `Err` naming route.
- `ordinary_http_route_classification_unchanged` — fixture unwrapped
  `http://127.0.0.1:0/x` + policy; assert `Authorized` plan (regression).

camel-core `route_controller_trait.rs` `bind_key_tests`:

- `master_wrapped_https_bind_key_uses_delegate_authority` — fixture
  `master:lock:https://0.0.0.0:8443/api`; assert `Some(BindKey { key:
  "0.0.0.0:8443", loopback: false })`.
- `master_wrapped_loopback_delegate_is_loopback` — fixture
  `master:lock:http://127.0.0.1:8080/x`; assert `loopback == true`.

camel-core `route_compiler_ext_tests.rs` (staging/start with stub `master`
component that records starts, mirroring `RecordingComponent`):

- `staging_rejects_wrapped_http_authenticated_naming_route` — fixture stub
  component registry (scheme `master`), provider registry, definition
  `master:lock:http://127.0.0.1:18080/x` + `.with_security_authenticator(
  Arc::new(StubAuth))` + `.with_provider_registry(Arc::new(providers(1, None)))`;
  act `controller.add_route`; assert `Err(RouteError)` naming route and
  `WRAPPED_SERVER_SECURITY_REJECTION`, and no `start:master` recorded.
- `staging_rejects_wrapped_http_provider_only_naming_route` — same stub,
  `master:lock:http://127.0.0.1:18080/x`, route id
  `wrapped-provider-stage`, `.with_security_provider("idp-a")` +
  `.with_provider_registry(Arc::new(providers(1, None)))`; `add_route` →
  `Err` naming route + constant; no `start:master`.
- `staging_rejects_wrapped_http_policy_naming_route` — same stub,
  `master:lock:http://127.0.0.1:18080/x`, route id `wrapped-policy-stage`,
  `.with_security_policy(allow_policy_config())` +
  `.with_provider_registry(Arc::new(providers(1, None)))`; `add_route` →
  `Err` naming route + constant; no `start:master`.
- `embedding_compile_entry_points_reject_wrapped_http_security` — fixture
  definition `master:lock:http://127.0.0.1:0/x` with route id
  `wrapped-embed`, `.with_security_authenticator(Arc::new(StubAuth))`,
  `.with_security_provider("idp-a")`,
  `.with_provider_registry(Arc::new(providers(1, None)))`; act build a
  FRESH definition for each call (`RouteDefinition` is not `Clone`) and call
  BOTH `controller.compile_route_definition(def_a)` and
  `controller.compile_route_definition_with_generation(def_b, 1)`; assert
  both return `Err` whose message contains `wrapped-embed` and the wrapper
  rejection wording.
- `start_wrapped_public_nonloopback_rejected_by_exposure_gate` — fixture
  stub registry, definition `master:lock:http://0.0.0.0:18099/x` no security;
  act `add_route` then `start_route`; assert `Err` naming `0.0.0.0:18099` and
  route id.
- `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate` — fixture
  same stub, add unwrapped `http://0.0.0.0:18099/a` (id `sibling-plain`) and
  wrapped `master:lock:http://0.0.0.0:18099/b` (id `sibling-wrapped`); act
  `start_route("sibling-wrapped")`; assert `Err` naming `0.0.0.0:18099`,
  `sibling-plain`, and `sibling-wrapped`.
- `start_wrapped_loopback_public_starts` — fixture
  `master:lock:http://127.0.0.1:18080/x`; act `add_route` + `start_route`;
  assert `Ok(())` (start only; the `Public`/`Http` plan assertion lives in
  `wrapped_http_no_security_compiles_public_http_plan`).
- `start_wrapped_public_nonloopback_acknowledged_starts` — fixture same
  `0.0.0.0:18099` with `BindExposureAcks` true (socket-free stub controller);
  assert `add_route` and `start_route` are `Ok(())`, then stop.

camel-test `tests/master_wrapped_security_test.rs` (real HTTP delegate
serving after leadership acquisition; a small test-only file added because
camel-core dev-deps cannot host real `camel-component-http` + `camel-master`
together without a publish-cycle violation — camel-test is the ADR-0055 leaf
sink and already hosts all master integration tests):

- `loopback_master_http_public_delegate_serves_after_leadership` — fixture
  `NoopPlatformService`, `MasterBundle`, `HttpComponent`, staged loopback
  port (bounded setup), route `master:lock:http://127.0.0.1:<port>/x` no
  security with a fixed body; act bounded `add_route_definition`/`start`,
  then a single bounded request-and-body retry loop under a 5-second
  `tokio::time::timeout` deadline (explicit `resp.text().await` Result
  handling, `yield_now`, no sleeps), bounded `stop`; assert status `200` and
  body matches.

## Affected crates

- `camel-core`: `lifecycle/adapters/route_security.rs`,
  `lifecycle/adapters/route_controller_trait.rs`, tests in those modules and
  `route_compiler_ext_tests.rs` / `route_controller_trait_tests.rs`.
- `camel-master`: no production change.
- `camel-test`: one test-only file (`tests/master_wrapped_security_test.rs`)
  for the real HTTP-delegate loopback guard; reason above.
- `docs/src/components/master.md`: minimal behavior note.

## Architecture boundaries

Control plane only (ADR-0061 Rule 1: plan compiles before listeners bind).
No data-plane change, no DSL change, no component-API change, no canonical
spec edit. Wrapped routes remain classified in `camel-core`, preserving the
component isolation (`xtask lint-component-deps`) and ADR-0032 trust
boundary. Reuses the ADR-0061 per-bind exposure gate unchanged.

## Alternatives considered

- Implement real `MasterConsumer::set_security_context` forwarding now:
  larger change requiring a follow-up feature `rc-c19md`, ADR-0061 addendum,
  and master delegate lifecycle coverage. Out of scope for the pre-final
  fail-closed fix.
- Treat `master:` as a separate transport in `TransportId`: adds a kernel
  vocabulary change for no benefit; the delegate is the effective transport.
- Leave over-depth wrapper chains as non-server (`Ok(None)`): a still-wrapped
  chain is an unresolved delegate (the master endpoint resolves only the
  immediate delegate scheme), not a valid non-server consumer; rejected at
  staging fail-closed instead.
