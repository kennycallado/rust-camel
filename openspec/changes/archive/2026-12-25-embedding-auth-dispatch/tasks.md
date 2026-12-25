# Tasks: embedding-auth-dispatch

Single delivery phase (design.md `## Phases`: one coherent slice — classify + gate + proof tests). Spec gate closed by ruling eopus-831b (verdict c); the frozen contract is restated in each task's Acceptance where relevant.

## camel-core

### Task 1.1: Dispatch gate type, classification, outermost wiring; fold probe into in-crate tests and delete it

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified — add `DispatchPlanGate`)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified — classify + wire)
- `crates/camel-core/src/lifecycle/adapters/route_security_tests.rs` (new — in-crate gate tests, `#[cfg(test)]` via `#[path]` from `route_security.rs` like the existing `route_compiler_ext_tests.rs` pattern)
- `crates/camel-core/tests/dispatch_gate_readiness_probe.rs` (deleted — its six assertions fold into the in-crate tests in this same task)

**Steps:**
1. In `route_security.rs`, add a private tower layer/service pair `DispatchPlanGate`/`DispatchPlanGateService<S>` mirroring `camel_processor::security_policy_layer::SecurityPolicyLayer`'s shape (Layer::layer + Service impl, `Clone` where inner is `Clone`):
   - constructor `DispatchPlanGate::new(plan: RouteSecurityPlan)`.
   - `poll_ready` returns `Poll::Ready(Ok(()))` UNCONDITIONALLY (never forwards downstream readiness).
   - `call(exchange)`: run `camel_auth::enforce_dispatch(&self.plan, &exchange)`; on `Err(denial)` return a ready future of `Err(denial)` WITHOUT cloning, polling or calling the inner service; on `Ok(())` take one owned instance `let mut svc = self.inner.clone()` and return a boxed future that runs `tower::ServiceExt::ready(&mut svc).await?` then `svc.call(exchange).await` on THAT instance (readiness `Err` propagates verbatim; no unreadied instance is ever called). Rationale comment cites `circuit_breaker.rs:263-315,345-350`.
   - helper `pub(crate) fn apply_dispatch_gate(processor: BoxProcessor, plan: &RouteSecurityPlan) -> BoxProcessor` that wraps ONLY when `!matches!(plan.access_mode, AccessMode::Public)` (Public plans and `None` plans never wrap).
2. In `route_compiler_ext.rs`, add enum `DispatchEnforcement { Embedded, Managed }` and a parameter of that type on `compile_route_impl`.
3. In `compile_route_impl`, for `Embedded` ONLY: before any partial move of `def` (next to the `transport`/`reply_seam` computation, ~line 774-779), classify via `compile_route_security_plan(&def, providers)` using `def.provider_registry` or a fresh empty `camel_auth::ProviderRegistry` fallback (same pattern as `route_controller.rs:721-728`); a classification `Err` aborts the compile with that exact error (route-naming `CamelError::RouteError`). For `Managed` do NOTHING new (no classification, no gate — managed hot-reload semantics byte-for-byte unchanged).
4. In `compile_route_impl`, for `Embedded` ONLY: after `build_eh_config_pipeline` and after the UoW wrap, wrap OUTERMOST: `processor = apply_dispatch_gate(self.scope_branch_mode(pipeline), plan)` when a non-Public plan exists (design.md prose "around `scope_branch_mode`" governs; the design pseudocode's inner order is superseded by the prose — record in the task report that the gate literally wraps the `scope_branch_mode` output, keeping the denial ahead of handler, UoW hooks, and steps; `BranchModeScope` is pass-through so the order is behaviorally equivalent).
5. Point the two PUBLIC constructors `compile_route_definition` and `compile_route_definition_with_generation` (route_compiler_ext.rs:888/:900) at `DispatchEnforcement::Embedded`; keep `compile_route_definition_pipeline` and `compile_route_definition_dry_pipeline` on `DispatchEnforcement::Managed`.
6. Create `route_security_tests.rs` (wired via `#[cfg(test)] #[path = "route_security_tests.rs"] mod route_security_tests;` in `route_security.rs`) and fold the probe assertions into in-crate tests against the PRODUCTION `DispatchPlanGateService`, re-declaring the probe's toy inners locally (`NeverReadyStep`, `ErrReadyStep`, `LatchStep` with fail/hold/release via `tokio::sync::Notify`, call counter). Folding note: the probe's forwarding/clone DEFECT-shape gates retire as evidence-only — the production gate is isolating by construction, so those shapes are inexpressible against it; their protective properties are carried by the direct `poll_ready` assertion (below) and the CB admitted-path test plus its mutation transcript. The named tests:
   - `gate_denies_carrierless_before_inner_readiness` (never-ready inner: raw `CamelError::Unauthenticated` returns immediately under `tokio::time::timeout`; inner never polled) and `gate_denies_carrierless_before_inner_error` (err-ready inner: unrelated error suppressed, inner neither polled nor called).
   - `gate_poll_ready_isolates_downstream_readiness`: direct `poll_ready` assertion — always `Poll::Ready(Ok(()))` regardless of inner readiness.
- `gate_admitted_call_readies_the_exact_instance_it_calls`: valid-carrier exchange through the gate over a clone-counting inner where EACH instance has a DISTINCT instance id (assigned at construction); an instance records its own id into a shared readied-ids registry when ITS `poll_ready` runs, and into a shared called-ids registry when ITS `call` runs; assert the sole readied id EXISTS, the sole called id EXISTS, and readied_id == called_id (readying clone A and calling clone B fails this assertion).
   - `gate_admitted_call_preserves_cb_half_open_probe_reservation`: production gate over REAL `camel_processor::circuit_breaker::{CircuitBreakerLayer}` with `CircuitBreakerConfig { failure_threshold: 1, success_threshold: 1, open_duration: Duration::ZERO, fallback: None }` tripped by one failing call; hold the first admitted (valid-carrier) call in flight on the latch; dispatch a second concurrently: assert exactly 1 inner call and the second gets `Err(CamelError::CircuitOpen(_))`; release; first completes Ok. No wall-clock sleeps; every wait/join under `tokio::time::timeout(5s)`.
   - MUTATION TRANSCRIPT (task log, not a commit): temporarily remove the `tower::ServiceExt::ready(&mut svc).await?;` line from `DispatchPlanGateService::call`, run this test — it MUST fail — then restore. Paste both runs into the task report.
7. Delete `crates/camel-core/tests/dispatch_gate_readiness_probe.rs` in this same task.

**Tests:** (executable specs)
- `gate_denies_carrierless_before_inner_readiness`: setup — `DispatchPlanGate` over `NeverReadyStep` with plan `AccessMode::Authenticated`, provider `"idp-a"`; action — `tower::ServiceExt::oneshot(gate, Exchange::default())`; assert — `Err(CamelError::Unauthenticated(_))`, inner `polled == false`; command — `cargo test -p camel-core gate_denies_carrierless_before_inner`; expected — pass after this task (fails to compile before). Companion: `gate_denies_carrierless_before_inner_error` (err-ready inner: unrelated error suppressed, inner neither polled nor called) — same command filter matches both.
- `gate_admitted_call_preserves_cb_half_open_probe_reservation`: setup — tripped `CircuitBreakerService` (half-open) under the production gate, latch holding call 1; action — two concurrent valid-carrier exchanges; assert — `step.calls == 1`, second = `Err(CamelError::CircuitOpen(_))`, release → first Ok; command — `cargo test -p camel-core gate_admitted_call_preserves_cb_half_open_probe_reservation`; expected — pass; mutation (ready line removed) → FAIL (transcript in task log).
- Carrier construction in tests: use `camel_auth::kernel_authenticate` with `camel_auth::credential_source::ExtractedToken` (exact path — there is NO `camel_auth::ExtractedToken` re-export) from the exchange's `Authorization: Bearer <token>` header (match `kernel_fail_closed_test.rs`'s in-crate equivalents) or the camel-auth native test helper path used by `route_compiler_ext_tests.rs` fixtures (`StubAuth` + `providers(1, None)` pattern from `route_compiler_ext_tests.rs:40-72`).
- `embedding_dispatch_auth_test` (committed RED, untouched in this task's file list): command — `cargo test -p camel-core --test embedding_dispatch_auth_test`; expected — the 2 committed tests turn GREEN here (wiring landed); record the RED→GREEN transcript (RED state: 2 failed / 0 passed at base `1b98e9925`, GREEN state after this task) in the task report.

**Acceptance:**
- `cargo test -p camel-core --lib` exit 0 with the new in-crate gate tests green.
- `cargo test -p camel-core --test embedding_dispatch_auth_test` exit 0 (RED→GREEN transcript in task report).
- `crates/camel-core/tests/dispatch_gate_readiness_probe.rs` no longer exists.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0 (no dead code — the gate is wired in this task).
- `cargo fmt --check --all` exit 0.
- `git diff 1b98e9925 -- crates/camel-core/src/lifecycle/adapters/route_controller.rs` shows NO changes in this task (public methods untouched until Task 1.3 rustdoc).

- [x] 1.1

### Task 1.2: Embedding acceptance, sentinel, classification-parity and swap-regression tests

**Files:**
- `crates/camel-core/tests/embedding_dispatch_auth_test.rs` (modified — extend)
- `crates/camel-core/src/lifecycle/adapters/route_security_tests.rs` (modified — swap regression, in-crate: needs `compile_route_definition_pipeline`, which is `pub(crate)`)

**Steps:**
1. Extend `embedding_dispatch_auth_test.rs` with a `RecordingStep` processor (Arc<AtomicUsize> counter) and fixture helpers mirroring `route_compiler_ext_tests.rs` (`StubAuth` TokenAuthenticator, `ProviderRegistry` with named providers `idp-a`/`idp-b`). Carrier minting uses `camel_auth::kernel_authenticate` with `camel_auth::credential_source::ExtractedToken` (exact path — `RouteDefinition` is NOT `Clone`, so every test builds definitions through small factory fns like `fn authed_def(provider: &str) -> RouteDefinition`).
2. Add the sentinel denial tests (spec "Fail-closed principal enforcement" scenarios): authenticated route with a `RecordingStep` — `embedding_denies_carrierless_with_sentinel` (assert `Err(CamelError::Unauthenticated(_))` returned to the caller AND step counter == 0; a handler-absorbed denial would surface as Ok, so a raw Err to the caller plus an untouched step IS the handler-not-invoked proof — state this in a comment), and `embedding_with_generation_denies_with_sentinel` (same via `compile_route_definition_with_generation`).
3. Add `embedding_denies_carrierless_even_with_working_error_handler` for BOTH public constructors: controller registers `camel_component_mock::MockComponent` and sets `ErrorHandlerConfig::dead_letter_channel("mock:dlq")` (a WORKING handler endpoint — `log:dlq` is not usable without a registered producer); assert the denial STILL returns `Err(CamelError::Unauthenticated(_))` to the caller, the step counter == 0, AND the mock endpoint `get_endpoint("dlq")` received-exchange count == 0 (zero handler calls, observable through the mock).
4. Add `embedding_admits_route_provider_carrier`: exchange with `Authorization: Bearer <token>`; mint via `camel_auth::kernel_authenticate` against the route's provider `idp-a`, install with `camel_auth::install_carrier`, dispatch — assert Ok and step counter == 1.
5. Add `embedding_denies_foreign_provider_carrier`: same route naming `idp-a`, carrier minted through `idp-b` — assert `Err(CamelError::Unauthenticated(_))` whose message names the provider mismatch (both provider names appear), step counter == 0.
6. Add `embedding_public_route_runs_without_carrier`: route with NO security declarations (`http://…` server consumer) — carrier-less dispatch runs (Ok, step counter == 1).
7. Add `embedding_non_consumer_route_runs_without_carrier`: `direct:in` route, no security — carrier-less dispatch runs (Ok, step counter == 1) — spec Req 1 "non-consumer route compiles without a plan or carrier requirement" scenario.
8. Add `embedding_authorized_denies_carrierless_before_policy` and `embedding_authorized_denies_foreign_carrier_before_policy`: route with `.with_security_policy(...)` where the policy is a locally-declared recording `SecurityPolicy` fixture `RecordingPolicy` (holds an `Arc<AtomicUsize>` evaluate counter, returns `AuthorizationDecision::Granted` when evaluated); carrier-less and foreign-carrier dispatches respectively — assert `Err(CamelError::Unauthenticated(_))` (the foreign-carrier variant's message names the Authorized-route provider mismatch) AND the policy evaluate counter == 0 (denial precedes policy evaluation).
9. Add the shared-classification proof `embedding_classification_failure_matches_staging` (ruling 831 test 1): build via factory `fn invalid_def() -> RouteDefinition` an authenticated definition naming provider `idp-missing` over a registry holding only `idp-a`; assert `controller.compile_route_definition(invalid_def())` fails with `CamelError::RouteError` whose `to_string()` EQUALS the `to_string()` of the error from `controller.add_route(invalid_def())` on a fresh controller (same classifier, same message).
10. Add the swap regression (ruling 831 test 2) in `route_security_tests.rs` (in-crate — internal constructors are `pub(crate)`), three layers:
    a. **Started-route full scenario** (`swap_started_route_idp_a_to_idp_b_keeps_managed_dispatch`): using a Notify-gated variant of the existing `DispatchProbeConsumer` pattern (`route_controller_tests.rs:5743-5759`) that RETAINS its `ConsumerContext` and dispatches on release: stage an `Authenticated` route whose managed plan resolves `idp-a` (original body = a first `RecordingStep`), `add_route`, `start_route`, then `controller.activate_cohort()` (fresh controllers start cohort-CLOSED — rc-jxkj; without it the probe dispatch parks forever), with ALL probe waits bounded by `tokio::time::timeout(5s)`; swap the RUNNING stateless route's pipeline through the internal constructor and the CHECKED swap — `compile_route_definition_pipeline(def_b, 1)` where `def_b` names `idp-b` and carries the replacement `RecordingStep`, applied via `controller.swap_pipeline(&route_id, compiled.processor)` (the concrete checked swap on `DefaultRouteController`, `route_controller.rs:1071`; `swap_pipeline_raw` is stopped-routes-only per its own contract, `route_controller.rs:1109-1117`, and MUST NOT be used here; the `swap_route_pipeline` name is the CamelContext port, not the controller method); release the consumer to dispatch an exchange carrying an `idp-a` carrier → assert Ok AND the replacement step counter == 1 (the swapped, gate-free pipeline executes); dispatch a second exchange carrying an `idp-b` carrier → assert denied `Err(CamelError::Unauthenticated(_))` BEFORE the replacement step (controller dispatch check against the MANAGED plan rejects the wrong provider — the sole dispatch denial point, exactly the frozen scenario).
    b. **Constructor companions** (same test file): `compile_route_definition_pipeline(def_b, 1)` output dispatched with an `idp-a` carrier executes (gate-free — the swapped pipeline cannot diverge from the managed plan); the SAME `def_b` through the PUBLIC `compile_route_definition` denies an `idp-a` carrier (the gate is on the public pair only).
    c. **Managed-skips-classification companion** (review finding 1): `compile_route_definition_pipeline(def_with_unresolvable_provider, 1)` — an authenticated definition naming a provider absent from its registry — must SUCCEED (Managed mode classifies nothing; had Managed wrongly classified, this compile would newly fail and break managed hot-reload).
    Spec-scenario disposition (updated per plan review): the started-route swap clause is NOW locally tested by (a) — no Docker deferral for THIS scenario. The Docker deferral (`integration-verification-deferred-to-CI: kernel_fail_closed_test`, ci.yml container job) applies ONLY to the pre-existing CI suite, unchanged by this change.
11. Inherited-scenario ownership (already-green tests this change must not break — named for review with their EXACT owners, no new work): sole/zero/multiple-provider fail-closed classification forms — `compilation_unnamed_policy_sole_provider_resolves`, `compilation_unnamed_policy_zero_providers_fails`, `compilation_unnamed_policy_multiple_providers_fails`, `compilation_named_provider_missing_fails` (`route_compiler_ext_tests.rs`); plan-before-start — `staging_attaches_plan_before_consumer_start_all_schemes` (`route_compiler_ext_tests.rs`); controller-side "missing wiring yields deny" — `dispatch_enforcement_denies_nonpublic_without_carrier` (`route_controller_tests.rs:5814`, local); policy-layer carrier-less denial — `policy_only_route_without_carrier_denies` (`camel-processor/src/security_policy_layer.rs:644`, separate crate's unit suite, untouched by this change); Docker-lane end-to-end carrier minting/denial — `kernel_fail_closed_test` (CI-owned).

**Tests:** (executable specs — every test above has name/setup/action/assert/command `cargo test -p camel-core --test embedding_dispatch_auth_test <name>` or `cargo test -p camel-core <name>` for the in-crate one; expected — these tests are AUTHORED in Task 1.2 and run GREEN against Task 1.1's landed implementation, verified in Task 1.2's own report; the two pre-existing committed tests keep their GREEN state from Task 1.1's transcript)

**Acceptance:**
- `cargo test -p camel-core --test embedding_dispatch_auth_test` exit 0 with ALL tests (old + new) green; paste the full pass list in the task report.
- `cargo test -p camel-core --lib` exit 0 (swap regression green: started-route scenario + constructor companions + Managed-skips-classification companion).
- `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.
- Shared-classifier structure check for review (machine-checkable, review finding 3): `rg -c "pub fn compile_route_security_plan" crates` prints exactly 1 (single definition, no copy); `rg -n "compile_route_security_plan\(" crates/camel-core/src --glob '!*_tests.rs'` returns exactly 3 lines — the definition (`route_security.rs`), the managed call site (`route_controller.rs:730`), and the embedded call site added in Task 1.1 (`route_compiler_ext.rs`) — i.e. ONE definition and exactly the TWO named call sites.

- [x] 1.2

### Task 1.3: Rustdoc on both public embedding methods

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified — doc comments ONLY)

**Steps:**
1. Replace the doc comment of `compile_route_definition` (~:926) with: the returned pipeline ENFORCES the route's dispatch plan (fail-closed, `camel_auth::enforce_dispatch` semantics — non-Public plan requires the kernel-minted carrier bound to the route's provider); a non-consumer route compiles without a plan and gains no carrier requirement; a classification failure fails the compile with the same route-naming error the managed staging path produces.
2. Replace the doc comment of `compile_route_definition_with_generation` (~:935) with the same contract plus the generation parameter note.
3. No signature or body changes — doc comments only.

**Tests:** none (doc-only)

**Acceptance:**
- `cargo doc -p camel-core --no-deps` exit 0.
- `git diff 1b98e9925 -- crates/camel-core/src/lifecycle/adapters/route_controller.rs` shows doc-comment-only changes to the two methods (no `pub fn` signature changes — API compatibility evidence for STAGE 4).
- `cargo fmt --check --all` exit 0.

- [x] 1.3

## Stage 3/4 command hooks (recorded per plan review; run at the corresponding stage)

- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` (camel-core lane row 1)
- `cargo test -p camel-core --lib --features test-support` (camel-core lane row 2)
- `cargo test -p camel-core` (full crate: unit + affected integration tests)
- `cargo build --workspace` and `bash scripts/gates-local.sh` exit 0 (transient `systemd-run --user --unit=gates-embedding-auth-dispatch --collect`, polled in-turn; `GATES_LANES` local rows only; Docker rows CI-owned)
- `cargo fmt --check --all`; `cargo clippy -p camel-core --all-targets -- -D warnings`
- API compatibility evidence: `cargo semver-checks -p camel-core` if available, else `git diff 1b98e9925 -- crates/camel-core/src/lifecycle/adapters/route_controller.rs` showing no `pub fn` signature changes to the two methods
- Changelog note: behavior tightened, source-compatible (embedding pipelines now fail closed)
- Docker: `kernel_fail_closed_test` has TWO recorded branches per ruling 831 — if Docker IS available locally: run `GATES_LANES=all GATES_REQUIRE_INFRA=1 bash scripts/gates-local.sh` (the ONLY consumer of `GATES_REQUIRE_INFRA`; emits the required-infra lane report) AND separately run the named suite `cargo test -p camel-test --features integration-tests --test kernel_fail_closed_test`; report BOTH outcomes. If NOT: record `integration_deferred_to_ci: kernel_fail_closed_test (ci.yml kernel_fail_closed_test container job)` in the STAGE 4 report
