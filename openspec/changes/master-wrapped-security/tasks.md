# Tasks: master-wrapped-security

Glossary: the bind is the effective **delegate authority** (`master:<lock>:<delegate>` keys on the delegate URI authority, never on the lock name).

## camel-core

### Task 1.1: Add red-first camel-core regression tests for wrapped security classification, bind key, and gate

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified — add the single rejection constant)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext_tests.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs` (modified — `mod bind_key_tests` only)

**Steps:**
1. In `route_security.rs`, add the one rejection-message constant used by tests and implementation: `pub(crate) const WRAPPED_SERVER_SECURITY_REJECTION: &str = "security forwarding to a wrapped server delegate is not supported";` (no other behavior change in this task).
2. In `route_compiler_ext_tests.rs`, add plan-compilation tests (using the existing `StubAuth`, `providers`, `allow_policy_config` fixtures):
   - `wrapped_http_authenticated_only_rejected_naming_route`: build `RouteDefinition::new("master:lock:http://127.0.0.1:0/x", vec![])` with route id `"wrapped-auth"`, `.with_security_authenticator(Arc::new(StubAuth))`, `.with_provider_registry(Arc::new(providers(1, None)))`; call `compile_route_security_plan`; assert `Err(CamelError::RouteError(msg))` where `msg` contains `"wrapped-auth"` and `WRAPPED_SERVER_SECURITY_REJECTION`.
   - `wrapped_http_provider_only_rejected_with_resolvable_provider`: same URI, route id `"wrapped-provider"`, `.with_security_provider("idp-a")`, `.with_provider_registry(Arc::new(providers(1, None)))` (registers `idp-a`); compile; assert `Err` message contains `"wrapped-provider"` and `WRAPPED_SERVER_SECURITY_REJECTION`.
   - `wrapped_http_policy_rejected_naming_route`: same URI, route id `"wrapped-policy"`, `.with_security_policy(allow_policy_config())`, `.with_provider_registry(Arc::new(providers(1, None)))`; compile; assert `Err` naming `"wrapped-policy"` and the constant.
   - `wrapped_http_no_security_compiles_public_http_plan`: same URI, route id `"wrapped-public"`, no security; compile; assert `Ok(Some(plan))`, `plan.access_mode` is `AccessMode::Public`, `plan.provider_ref == None`, `plan.transport == TransportId::Http`.
   - `wrapped_non_server_compiles_no_plan`: `master:lock:timer:tick?period=1000`, route id `"wrapped-timer"`; compile; assert `Ok(None)`.
   - `over_depth_wrapper_chain_rejected`: build URI by prefixing `"master:lock:"` `MAX_WRAPPER_DEPTH + 1` times to `"http://127.0.0.1:0/x"`, route id `"wrapped-deep"`; compile; assert `Err` message contains `"wrapped-deep"`.
   - `ordinary_http_route_classification_unchanged`: `http://127.0.0.1:0/x` route id `"plain-http"`, `.with_security_policy(allow_policy_config())`, `.with_provider_registry(Arc::new(providers(1, None)))`; compile; assert `Ok(Some(plan))` with `AccessMode::Authorized(_)` and `TransportId::Http`.
3. Add an embedding-entry-point test using `DefaultRouteController` (`route_compiler_ext_tests.rs` already imports `DefaultRouteController` and `RecordingComponent`):
   - `embedding_compile_entry_points_reject_wrapped_http_security`: construct a controller with a stub component registry; build TWO fresh `RouteDefinition` values (not `Clone`) for `master:lock:http://127.0.0.1:0/x`, route id `"wrapped-embed"`, `.with_security_authenticator(Arc::new(StubAuth))`, `.with_security_provider("idp-a")`, `.with_provider_registry(Arc::new(providers(1, None)))`; call `controller.compile_route_definition(def_a)` and `controller.compile_route_definition_with_generation(def_b, 1)`; assert both are `Err` whose message contains `"wrapped-embed"` and `WRAPPED_SERVER_SECURITY_REJECTION`.
4. Add the staging/start tests in `route_compiler_ext_tests.rs` using a stub `master` component (register `RecordingComponent` with scheme `"master"`, and for the sibling test also scheme `"http"`). Add a comment in EACH test that the stub components never bind sockets: `127.0.0.1:18080` / `0.0.0.0:18099` are bind-key strings only, never bound:
   - `staging_rejects_wrapped_http_authenticated_naming_route`: stub registry with `master`; `controller.add_route` of `master:lock:http://127.0.0.1:18080/x` route id `"wrapped-auth-stage"` with `.with_security_authenticator(Arc::new(StubAuth))` + `.with_provider_registry(Arc::new(providers(1, None)))`; assert `Err(CamelError::RouteError(msg))` where `msg` contains `"wrapped-auth-stage"` and `WRAPPED_SERVER_SECURITY_REJECTION`; assert the stub recording log has no `"start:master"` entry.
   - `staging_rejects_wrapped_http_provider_only_naming_route`: same stub registry; `add_route` of `master:lock:http://127.0.0.1:18080/x` route id `"wrapped-provider-stage"` with `.with_security_provider("idp-a")` + `.with_provider_registry(Arc::new(providers(1, None)))` (resolvable `idp-a`); assert `Err(RouteError)` containing `"wrapped-provider-stage"` and the constant; no `"start:master"` recorded.
   - `staging_rejects_wrapped_http_policy_naming_route`: same stub registry; `add_route` of `master:lock:http://127.0.0.1:18080/x` route id `"wrapped-policy-stage"` with `.with_security_policy(allow_policy_config())` + `.with_provider_registry(Arc::new(providers(1, None)))`; assert `Err(RouteError)` containing `"wrapped-policy-stage"` and the constant; no `"start:master"` recorded.
   - `start_wrapped_public_nonloopback_rejected_by_exposure_gate`: stub `master` registry; add `master:lock:http://0.0.0.0:18099/x` route id `"wrapped-gate"` no security; `add_route` Ok; `start_route("wrapped-gate")` returns `Err` whose message contains `"0.0.0.0:18099"` and `"wrapped-gate"`.
   - `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`: stub `master` + `http` registry; add unwrapped `http://0.0.0.0:18099/a` route id `"sibling-plain"` and wrapped `master:lock:http://0.0.0.0:18099/b` route id `"sibling-wrapped"` (no security, no acks; IDs are non-overlapping substrings); `start_route("sibling-wrapped")` returns `Err` whose message contains `"0.0.0.0:18099"`, `"sibling-plain"`, and `"sibling-wrapped"`.
   - `start_wrapped_loopback_public_starts`: stub `master` registry; add `master:lock:http://127.0.0.1:18080/x` route id `"wrapped-loopback"` no security; `add_route` Ok; `start_route` Ok (no plan assertion here — the Public/Http plan assertion belongs to Task 1.2's `wrapped_http_no_security_compiles_public_http_plan`); stop route.
   - `start_wrapped_public_nonloopback_acknowledged_starts`: reuse the socket-free `RecordingComponent` controller setup from `route_compiler_ext_tests.rs` staging helper (`:510-540` pattern); `controller.set_bind_exposure_acks(BindExposureAcks::new(HashMap::from([("0.0.0.0:18099".to_string(), true)])))`; add `master:lock:http://0.0.0.0:18099/x` route id `"wrapped-acked"` no security; assert `add_route` Ok and `start_route` Ok; stop route. Comment that `0.0.0.0:18099` is a bind key only and the stub component never binds.
5. In `route_controller_trait.rs` `mod bind_key_tests`, add:
   - `master_wrapped_https_bind_key_uses_delegate_authority`: `bind_key_from_uri("master:lock:https://0.0.0.0:8443/api")` returns `Some` with `key == "0.0.0.0:8443"` and `loopback == false`.
   - `master_wrapped_loopback_delegate_is_loopback`: `bind_key_from_uri("master:lock:http://127.0.0.1:8080/x")` returns `Some` with `loopback == true`.
6. Run the baseline BEFORE adding production code:
   `cargo test -p camel-core --lib --features test-support` (tests compile because the constant is added in step 1). Record exact baseline outcomes:
   - RED (assertion/behavior failures only; compile_route_security_plan returns `Ok(None)` and bind_key_from_uri returns `None`): `wrapped_http_authenticated_only_rejected_naming_route`, `wrapped_http_provider_only_rejected_with_resolvable_provider`, `wrapped_http_policy_rejected_naming_route`, `wrapped_http_no_security_compiles_public_http_plan`, `over_depth_wrapper_chain_rejected`, `embedding_compile_entry_points_reject_wrapped_http_security`, `staging_rejects_wrapped_http_authenticated_naming_route`, `staging_rejects_wrapped_http_provider_only_naming_route`, `staging_rejects_wrapped_http_policy_naming_route`, `start_wrapped_public_nonloopback_rejected_by_exposure_gate`, `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`, `master_wrapped_https_bind_key_uses_delegate_authority`, `master_wrapped_loopback_delegate_is_loopback`.
   - GREEN guards: `wrapped_non_server_compiles_no_plan`, `ordinary_http_route_classification_unchanged`, `start_wrapped_loopback_public_starts`, `start_wrapped_public_nonloopback_acknowledged_starts`.

**Tests:** (executable spec)
- `wrapped_http_authenticated_only_rejected_naming_route`: fixture above → compile → `Err` naming route + `WRAPPED_SERVER_SECURITY_REJECTION`.
- `wrapped_http_provider_only_rejected_with_resolvable_provider`: provider-only resolvable fixture → compile → `Err` naming route + constant.
- `wrapped_http_policy_rejected_naming_route`: policy fixture → compile → `Err` naming route.
- `wrapped_http_no_security_compiles_public_http_plan`: no-security fixture → compile → `Ok(Some(Public/Http plan))`.
- `wrapped_non_server_compiles_no_plan`: `master:lock:timer:tick?period=1000` → compile → `Ok(None)`.
- `over_depth_wrapper_chain_rejected`: `MAX_WRAPPER_DEPTH + 1` wrappers → compile → `Err` naming route.
- `ordinary_http_route_classification_unchanged`: unwrapped policy http → `Authorized`/`Http` plan.
- `embedding_compile_entry_points_reject_wrapped_http_security`: fresh defs to both controller compile entry points → both `Err` naming route + constant.
- `staging_rejects_wrapped_http_authenticated_naming_route`: `add_route` → `Err` naming route + constant; no stub start recorded.
- `staging_rejects_wrapped_http_provider_only_naming_route`: provider-only `add_route` → `Err` naming route + constant; no stub start recorded.
- `staging_rejects_wrapped_http_policy_naming_route`: policy `add_route` → `Err` naming route + constant; no stub start recorded.
- `start_wrapped_public_nonloopback_rejected_by_exposure_gate`: `start_route` → `Err` naming `0.0.0.0:18099` and route.
- `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`: `start_route` → `Err` naming bind and `sibling-plain` + `sibling-wrapped`.
- `start_wrapped_loopback_public_starts`: `start_route` → `Ok` (start only).
- `start_wrapped_public_nonloopback_acknowledged_starts`: acked `start_route` → `Ok`.
- `master_wrapped_https_bind_key_uses_delegate_authority`: `bind_key_from_uri` → `0.0.0.0:8443`, non-loopback.
- `master_wrapped_loopback_delegate_is_loopback`: `bind_key_from_uri` → loopback `true`.
- Command: `cargo test -p camel-core --lib --features test-support`; expected RED on baseline for the behavior-change tests, GREEN for guards.

**Acceptance:**
- All listed test functions exist and compile.
- Baseline run record shows the expected RED/GREEN split (only behavior/constant disagreement allowed).
- No test binds a socket; every socket-free assertion comment is present.

- [x] 1.1

## camel-test

### Task 2.1: Add real HTTP-delegate loopback guard and AGENTS.md lane rows

**Files:**
- `crates/camel-test/tests/master_wrapped_security_test.rs` (new)
- `AGENTS.md` (modified — `## COMPONENT LANES`)

**Steps:**
1. Create `crates/camel-test/tests/master_wrapped_security_test.rs` using the staged-listener harness (`mod support; use support::stage_http_listener;`) and `tokio::time::timeout` bounds (no sleeps, no free-port probes, no socket binds outside the staged listener). Use `NoopPlatformService`, `MasterBundle::from_toml(empty)`, `HttpComponent`, `LogComponent`, `RouteBuilder`, `CamelContext`.
2. Implement `loopback_master_http_public_delegate_serves_after_leadership`:
   - `let port = tokio::time::timeout(Duration::from_secs(10), stage_http_listener("127.0.0.1")).await.expect("staged listener within deadline");`
   - Build context with `NoopPlatformService`, register `MasterBundle`, `HttpComponent`, `LogComponent`; bound the async `CamelContext::builder().platform_service(Arc::new(NoopPlatformService::default())).build()` await with `tokio::time::timeout(Duration::from_secs(10), build_future)` (explicit setup bound).
   - Route: `RouteBuilder::from(&format!("master:wrapguard:http://127.0.0.1:{port}/x")).route_id("master-wrap-guard").set_body(Value::String("ok".into())).set_header("CamelHttpResponseCode", Value::Number(200.into())).to("log:info?showBody=false").build().unwrap()`.
   - Bound the `add_route_definition(route)` future and the `ctx.start()` future each with `tokio::time::timeout(Duration::from_secs(10), future)` and assert both succeed.
   - Readiness strategy inside ONE bounded request-and-body operation with the design's 5-second deadline: wrap a loop in `tokio::time::timeout(Duration::from_secs(5), async { loop { if let Ok(resp) = client.get(url).send().await { let status = resp.status(); if let Ok(body) = resp.text().await { if status == 200 { return body; } } } tokio::task::yield_now().await; } })`; unwrap the outer timeout with a panic message; assert the returned body contains `"ok"`. Body-read success is explicit (`resp.text().await` returns a `Result`; only `Ok(body)` with status `200` returns). The loop re-attempts the request and body read under the single deadline until the delegate is serving (no sleeps, no free-port helper).
   - Bound `ctx.stop()` with `tokio::time::timeout(Duration::from_secs(10), ctx.stop())` and assert it succeeds.
3. In `AGENTS.md` `## COMPONENT LANES`, add:
   - `camel-test | local | cargo test -p camel-test --test master_wrapped_security_test`
   - duplicate-owner row `camel-core | local | cargo test -p camel-test --test master_wrapped_security_test`
   - duplicate-owner row `camel-master | local | cargo test -p camel-test --test master_wrapped_security_test`
   Put them adjacent to the existing camel-test rows with a short comment naming this change and the duplicate-owner precedent (`sql_deadline_ordering`).
4. Run the new row NOW, before Task 1.2, on baseline production code: `cargo test -p camel-test --test master_wrapped_security_test` must PASS (GREEN guard on `f146c500f`-equivalent code). Record this baseline result, then rerun the same command after Task 1.3 and confirm PASS again.

**Tests:**
- `loopback_master_http_public_delegate_serves_after_leadership`: staged loopback listener + `master:`+`http:` route, no security → bounded setup/start Ok → one bounded retry GET-and-body loop (5 s deadline) reaches status `200` and body contains `"ok"` → bounded stop Ok.
- Command: `cargo test -p camel-test --test master_wrapped_security_test`; expected PASS.

**Acceptance:**
- New test passes; no `sleep`, no free-port helper, every await (listener staging, context build, add/start, request+body with 5 s deadline, stop) is bounded by `tokio::time::timeout`.
- `AGENTS.md` has the new camel-test row plus camel-core and camel-master duplicate-owner rows.
- `cargo xtask lint-no-free-port`, `lint-test-sleep`, `lint-unbounded-wait`, `lint-component-deps`, `lint-doc-links` exit 0 (doc-links after Task 3.1 as well).

- [x] 2.1

## camel-core

### Task 1.2: Unwrap wrapper schemes in plan compilation and fail closed for wrapped secured server routes

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified)

**Steps:**
1. Change `effective_consumer_uri` visibility from private `fn` to `pub(crate) fn` (keep its `MAX_WRAPPER_DEPTH` loop). Reuse the `WRAPPED_SERVER_SECURITY_REJECTION` constant added in Task 1.1.
2. In `compile_route_security_plan`:
   - Compute `let raw_uri = definition.from_uri();`, `let effective = effective_consumer_uri(raw_uri);`, `let wrapped = effective != raw_uri;`.
   - If `unwrap_delegate_uri(effective).is_some()` (depth bound reached with a still-wrapped chain), return `Err(CamelError::RouteError(format!("route '{route_id}': wrapper chain exceeds the maximum wrapper depth")))` naming the route; use `definition.route_id()` before the transport check.
   - Classify with `let Some(transport) = consumer_transport_from_uri(effective) else { return Ok(None); };`.
   - After obtaining `policy`, `declared_provider`, and `authenticator`, and BEFORE the `Public` short-circuit / provider resolution: if `wrapped` and any of `policy.is_some() || declared_provider.is_some() || definition.security_authenticator().is_some()` is true, return `Err(CamelError::RouteError(format!("route '{route_id}': {WRAPPED_SERVER_SECURITY_REJECTION}")))`. This runs for both managed staging and embedding compile paths (same classifier).
   - Leave the `Public` plan construction and provider/capability logic otherwise unchanged, using the delegate `transport`. Non-wrapped routes take identical paths as before.
3. Run `cargo fmt` on the file; do not alter unrelated comments beyond updating the module doc/comment if needed.

**Tests:** (from Task 1.1 — classifier/plan/staging tests only; bind-key and start-gate tests belong to Task 1.3)
- `wrapped_http_authenticated_only_rejected_naming_route`, `wrapped_http_provider_only_rejected_with_resolvable_provider`, `wrapped_http_policy_rejected_naming_route`, `wrapped_http_no_security_compiles_public_http_plan`, `over_depth_wrapper_chain_rejected`, `embedding_compile_entry_points_reject_wrapped_http_security`, `staging_rejects_wrapped_http_authenticated_naming_route`, `staging_rejects_wrapped_http_provider_only_naming_route`, `staging_rejects_wrapped_http_policy_naming_route` turn GREEN.
- `ordinary_http_route_classification_unchanged`, `wrapped_non_server_compiles_no_plan` stay GREEN.
- Commands (run each): `cargo test -p camel-core --lib --features test-support wrapped_http_`, `cargo test -p camel-core --lib --features test-support embedding_compile_entry_points_reject_wrapped_http_security`, `cargo test -p camel-core --lib --features test-support staging_rejects_wrapped_http_`, `cargo test -p camel-core --lib --features test-support over_depth_wrapper_chain_rejected`, `cargo test -p camel-core --lib --features test-support wrapped_non_server_compiles_no_plan`, `cargo test -p camel-core --lib --features test-support ordinary_http_route_classification_unchanged`.

**Acceptance:**
- Those tests pass.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.

- [x] 1.2

### Task 1.3: Key `bind_key_from_uri` on the effective consumer URI

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_controller_trait.rs` (modified)

**Steps:**
1. Import the helper in `route_controller_trait.rs`:
   `use crate::lifecycle::adapters::route_security::effective_consumer_uri;`
   (or `super::route_security::effective_consumer_uri` if consistent with imports).
2. At the start of `bind_key_from_uri`, rebind `let uri = effective_consumer_uri(uri);` before the existing scheme split/`http|https|ws|wss|grpc` check. Leave `mcp:`/`wasm:` out of this keying (component-owned gates) and leave loopback/hostname logic unchanged.
3. Verify `plans_for_bind` (route_controller.rs) and `bind_is_running` now match wrapped and unwrapped routes on the same delegate authority without further edits.

**Tests:**
- `master_wrapped_https_bind_key_uses_delegate_authority`, `master_wrapped_loopback_delegate_is_loopback`.
- `start_wrapped_public_nonloopback_rejected_by_exposure_gate`, `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`, `start_wrapped_loopback_public_starts`, `start_wrapped_public_nonloopback_acknowledged_starts`.
- Commands: `cargo test -p camel-core --lib --features test-support bind_key_tests` and `cargo test -p camel-core --lib --features test-support start_wrapped_` (all Task 1.1 tests GREEN).

**Acceptance:**
- All Task 1.1 tests pass.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.

- [x] 1.3

## Docs

### Task 3.1: Document fail-closed wrapped security behavior in master.md

**Files:**
- `docs/src/components/master.md` (modified)

**Steps:**
1. In the `## Consumer` (or `## URI`) section, add a short STE-style note:
   - A `master:` route whose delegate is a server transport (`http`, `https`, `ws`, `wss`, `grpc`, `mcp`, `wasm`) and that declares security (policy, provider, or authenticator) fails at route load with an error naming the route. Security-context forwarding to delegates is not supported yet (`rc-c19md`).
   - A non-loopback wrapped delegate bind that serves a public route needs `allow_public_exposure = true` for the delegate bind, as for an unwrapped listener.
   - A loopback wrapped route with no security declaration is unchanged.
2. Keep the edit minimal (a short paragraph under Consumer/URI); do not change camel-master behavior sections or add speculative claims.

**Tests:**
- `cd docs && mdbook test` exits 0.
- `cargo xtask lint-doc-links` exits 0.
- Command: `openspec validate master-wrapped-security --type change --json` exits 0.

**Acceptance:**
- `docs/src/components/master.md` states both required points (rejection until `rc-c19md`; non-loopback `allow_public_exposure`) with loopback unchanged.
- `mdbook test` and `lint-doc-links` exit 0.

- [x] 3.1

## Scenario coverage map

Added scenarios (all exercised by new tests):

- `wrapped server route with Authenticated declaration fails staging` → `staging_rejects_wrapped_http_authenticated_naming_route` + `wrapped_http_authenticated_only_rejected_naming_route` (Task 1.1/1.2)
- `wrapped server route with provider-only declaration fails staging` → `staging_rejects_wrapped_http_provider_only_naming_route` + `wrapped_http_provider_only_rejected_with_resolvable_provider`
- `wrapped server route with authorization policy fails compilation` → `staging_rejects_wrapped_http_policy_naming_route` + `wrapped_http_policy_rejected_naming_route`
- `embedding compile rejects wrapped server route declaring security` → `embedding_compile_entry_points_reject_wrapped_http_security`
- `wrapped server route without security compiles Public delegate plan` → `wrapped_http_no_security_compiles_public_http_plan`
- `wrapped non-server consumer compiles no plan` → `wrapped_non_server_compiles_no_plan`
- `over-depth wrapper chain is rejected` → `over_depth_wrapper_chain_rejected`
- `wrapped non-loopback public delegate refused without acknowledgment` → `start_wrapped_public_nonloopback_rejected_by_exposure_gate`
- `wrapped and unwrapped public siblings on one delegate bind are named` → `start_wrapped_and_unwrapped_public_siblings_both_named_by_gate`
- `wrapped loopback public delegate passes without acknowledgment` → `start_wrapped_loopback_public_starts` (stub start) + `loopback_master_http_public_delegate_serves_after_leadership` (real HTTP delegate serves, camel-test)

Retained scenarios (existing coverage; local vs inherited):

- Route security plan compilation retained scenarios → existing `route_compiler_ext_tests.rs` (`compilation_public_default_no_declaration`, `compilation_unnamed_policy_sole_provider_resolves`, `compilation_unnamed_policy_zero_providers_fails`, `compilation_unnamed_policy_multiple_providers_fails`, `compilation_named_provider_missing_fails`, `staging_attaches_plan_before_consumer_start_all_schemes`), `route_security_tests.rs` (dispatch gate readiness), `tests/embedding_dispatch_auth_test.rs` (compile-only/embedding/direct/non-consumer scenarios), and `route_security_tests.rs::swap_started_route_idp_a_to_idp_b_keeps_managed_dispatch` for managed hot-swap enforcement semantics.
- Per-bind exposure gate retained scenarios → existing `route_controller_trait_tests.rs` (`gate_refuses_nonloopback_public_without_ack`, `gate_names_all_public_routes_on_the_bind`, `gate_acknowledged_warns_and_passes`, `gate_loopback_public_needs_no_ack`) and `route_compiler_ext_tests.rs::gate_ack_does_not_excuse_failed_sibling` for the misconfigured-sibling scenario.
- `wasm source bind runs the same gate` → INHERITED WASM coverage requiring a prebuilt wasm32-wasip2 guest: `crates/components/camel-component-wasm/tests/source_bind_gate.rs::non_loopback_public_gate_with_and_without_ack`, owned by the allowlisted `--ignored` loop in `.github/workflows/ci.yml:651-660`; not run by the local gates in this mission.

## Verification

### Task 4.1: Run final verification gates and record exit codes

**Files:** none (verification only; fix code only if a gate fails and re-run affected gates)

**Steps:**
1. Run each command from the worktree root `/home/shared/rust-camel-worktrees/master-wrapped-security` with `CARGO_TARGET_DIR=/home/shared/tmp/master-wrapped-security/target` and `TMPDIR=/home/shared/tmp` (foreground; never detach). Nix wrapper rule: when `$IN_NIX_SHELL` is unset, wrap every command in `nix develop -c <command>` (and `nix develop -c bash -c '<cmd>'` for the `cd docs && mdbook test` pair); when `$IN_NIX_SHELL` is set, run directly.
   - `cargo fmt --check --all`
   - `cargo clippy -p camel-core -p camel-test --all-targets -- -D warnings`
   - `cargo test -p camel-core --lib --features test-support`
   - `cargo test -p camel-core --test embedding_dispatch_auth_test`
   - `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   - `cargo test -p camel-test --test master_wrapped_security_test`
   - `cargo test -p camel-master`
   - `cargo xtask lint-no-free-port`
   - `cargo xtask lint-test-sleep`
   - `cargo xtask lint-unbounded-wait`
   - `cargo xtask lint-component-deps`
   - `cargo xtask lint-doc-links`
   - `cd docs && mdbook test`
   - `openspec validate master-wrapped-security --type change --json`
   - `bash scripts/gates-local.sh`
2. Record each exit code in the task notes/park report; any non-zero exit blocks completion and returns to the owning task.
3. Dispatch `@reviewers/r_gpt` for the HOLISTIC review on the complete diff (`git diff $(git merge-base HEAD main)..HEAD` plus the change artifacts); resolve every critical/important/legitimate-minor finding and re-review; write `.review.json` (verdict + reviewer + impl_hash) inside the change dir; only then park at the merge gate.

**Tests:** all commands listed in step 1 plus the holistic review (no new test code).

**Acceptance:**
- Every command in step 1 exits 0, including `bash scripts/gates-local.sh`.
- Gate table with exit codes recorded for the park report; N/A rows enumerated.
- Holistic review verdict recorded in `openspec/changes/master-wrapped-security/.review.json`; no unresolved critical/important/legitimate-minor findings.

- [x] 4.1
