# Tasks: ws-connection-lifetime

Single delivery phase (`design.md` has no `## Phases` section): one coherent
slice inside `camel-component-ws` — connection lifetime, in-place policy
closure with authentication snapshot, bounded close path, tests and docs.

**Spec coverage map** (blessed delta `openspec/changes/ws-connection-lifetime/specs/ws-component/spec.md`):

- `ws-component` ADDED "Server-mode connection lifetime":
  - exp claim closes 1008 at deadline → Task 1.1 `ws_exp_deadline_closes_1008_and_removes_registry`, impl Tasks 2.4-2.5
  - max_connection_lifetime closes earlier than exp → Task 1.1 `ws_max_connection_lifetime_closes_1008_before_exp`, impl Tasks 2.1, 2.5
  - no deadline when neither present → Task 1.1 `ws_no_deadline_keeps_connection_open`, impl Task 2.5
  - already-expired admission never push-eligible → Task 1.1 `ws_already_expired_admission_not_registered_and_closes_1008`, impl Task 2.4
  - deadline stays live while route channel blocked → Task 1.1 `ws_exp_deadline_fires_while_route_channel_blocked`, impl Task 2.5
  - no application write starts after close decision → Task 2.3 gated-sink unit tests, Task 2.5
  - in-flight application write disconnects → Task 2.3 gated-sink unit tests
- `ws-component` ADDED "Server-mode path security policy change closure":
  - swap to stricter role plan closes 1008 → Task 1.2 `ws_policy_swap_to_stricter_role_closes_1008`, impl Task 2.7
  - Public-to-protected swap closes 1008 → Task 1.2 `ws_policy_swap_public_to_protected_closes_1008`, impl Task 2.7
  - provider or effective audience binding change closes → Task 1.2 `ws_policy_binding_change_closes_1008`, impl Task 2.7
  - plan audience override masking provider tightening → Task 1.2 `ws_effective_audience_binding_tightening_closes_1008`, impl Task 2.7
  - protected-absent-protected keeps valid carrier → Task 1.2 `ws_protected_absent_protected_keeps_connection_open`, impl Task 2.7
  - equivalent policy replacement leaves connection open → Task 1.2 `ws_equivalent_policy_swap_keeps_connection_open`, impl Task 2.7
  - absent policy entry leaves established connection open → Task 1.2 `ws_absent_policy_entry_does_not_close`, impl Task 2.7
  - managed path with missing plan rejects new admission → Task 1.3 `ws_managed_path_missing_plan_rejects_new_admission`, impl Tasks 2.2, 2.6
  - stuck policy evaluation exhausts episode budget → Task 1.4 `ws_policy_eval_timeout_closes_1008`, impl Tasks 2.7-2.8
  - replacement during pending evaluation not bypassed → Task 1.4 `ws_policy_swap_during_pending_eval_uses_latest_plan`, impl Task 2.8
  - plan replaced during authentication refuses registration → Task 1.3 `ws_policy_admission_snapshot_mismatch_refuses_registration`, impl Task 2.6
  - provider-only change behind identical plan fields → Task 1.3 `ws_provider_only_change_identical_plan_closes_1008`, impl Task 2.7
  - provider replaced during authentication refuses registration → Task 1.3 `ws_provider_change_during_auth_refuses_registration`, impl Task 2.6
  - first publication on legacy path marks managed → Task 1.3 `ws_legacy_path_publication_marks_managed`, impl Tasks 2.2, 2.6
  - repeated supersession shares the episode budget → Task 1.4 `ws_policy_episode_budget_not_extended_by_repeated_supersession`, impl Task 2.8
  - absent/Public plan during pending evaluation keeps socket open → Task 1.4 `ws_absent_plan_during_pending_eval_keeps_socket_open`, impl Task 2.8
  - lifetime deadline fires during pending evaluation → Task 1.4 `ws_lifetime_deadline_fires_during_pending_policy_eval`, impl Task 2.8
  - revocation records metric and warn → Task 1.4 `ws_policy_revocation_records_metric_and_warn`, impl Task 2.7
- `ws-component` ADDED "Per-frame policy denial keeps the connection open":
  - denied inbound frame leaves socket usable → Task 1.2 `ws_per_frame_denial_keeps_socket_open`, impl none (behavior preserved by Task 2.7)
- `ws-component` MODIFIED "Server-mode admission state consistency":
  - start publishes plan before dispatch entry → Task 2.6 `finish_start_publishes_plan_before_dispatch_entry_and_stop_removes_dispatch_before_plan`
  - stop removes dispatch entry before plan → same Task 2.6 test
  - binding snapshot never observes a mixed binding → Task 2.6 `binding_snapshot_never_observes_mixed_binding`
  - stale upgrade does not enter replacement binding → existing `tests/ws_upgrade_authorization_test.rs` `ws_stale_upgrade_does_not_register_into_replacement_binding` (Task 2.6 acceptance runs it)
  - live publication/registration atomicity → Task 1.3 `ws_policy_admission_snapshot_mismatch_refuses_registration`, Task 2.6 unit tests, impl Tasks 2.2, 2.6

**Plan-level constraints (ruling `ruling-eopus-rc-6rhvr-spec-loop-2026-12-29.md` §4):**
private `AuthSnapshot` resolved through public `ProviderRegistry::resolve` (do
NOT change camel-auth API); no public layout changes to `WsPathConfig` or
`WsAppState`; only new public items are `WsAppState::publish_path_policy`
(`#[must_use]` on bool) and the `maxConnectionLifetimeMs` /
`max_connection_lifetime_ms` option; `uri_options_count_parity` becomes 15;
paused-time tests with bounded waits, no bare sleeps or free ports; STE docs
in `camel-ws/CONTEXT.md`, `camel-ws/README.md`, `docs/src/services/auth.md`;
no gRPC code changes (residual bd `rc-d6rt5`).

**Red-first ordering:** Tasks 1.1-1.4 run before any implementation task.
Every test in `ws_connection_lifetime_test.rs` runs through one wrapper
`run_bounded(fut)` that races exactly TWO arms: an independent real-time
thread watchdog (15 s wall clock) and `tokio::time::timeout(Duration::from_secs(180), fut)`
(virtual budget larger than every deliberate virtual-time advance in a test).
A RED outcome is a failure under either clock, never a hang.

## camel-component-ws tests

### Task 1.1: Integration harness and lifetime red-first tests

**Files:**
- `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs` (new)

**Steps:**
1. Create the integration test file with the real-consumer harness lifted from
   `ws_upgrade_authorization_test.rs`: `struct Harness { uri: String,
   consumer: WsConsumer, path_registry: Arc<WsConnectionRegistry>,
   _server_registry: Arc<ServerRegistry> }` (keep-alive components are
   underscore-prefixed; `state` and `route_rx` fields are added in Task 1.2 at
   first use; in Task 1.1 `state` stays a local used to read
   `path_registry`). Every Task 1.1 test ends with
   `h.consumer.stop().await.unwrap()` so `consumer` is read. Build `async fn
   start_harness_with(uri_suffix: &str, mutate: impl FnOnce(&mut
   WsEndpointConfig), ctx: SecurityContext) -> Harness` that binds
   `127.0.0.1:0`, builds `ws://127.0.0.1:{port}{PATH}{uri_suffix}`, uses
   `WsConsumer::with_server_registry`, `set_security_context`,
   `ConsumerContext::new(route_tx, CancellationToken::new(), ROUTE_ID)`,
   `start_with_listener`, then `server_registry.get_or_spawn("127.0.0.1",
   port, None, Arc::new(NoopRuntimeObservability), ROUTE_ID.to_string())` to
   read `state` and `state.registries.get(PATH)`. Add `async fn
   start_harness(uri_suffix: &str, ctx: SecurityContext) -> Harness` and
   helpers `connect_with(uri, headers) -> Result<(ClientStream, u16), u16>`,
   `wait_registry_len(reg, expected)` (real-clock bounded timeout),
   `wait_registry_len_paused(reg, expected)` (bounded loop of `yield_now`
   only, never calls `tokio::time::advance`, panics after 10 000 yields if the
   length does not match), `send_broadcast(uri, text)`,
   `recv_text(stream) -> String`, `recv_close(stream) -> u16` (filters
   Ping/Pong, returns the Close frame code, panics on text/None/Err),
   `recv_close_watch_len(stream, reg) -> (u16, usize)` (same, sampling
   `reg.len()` with `yield_now` while waiting and returning the maximum
   observed length), and `cookie_header(token)`.
2. Add provider fixtures: `fn static_provider_registry(token: &str,
   principal: Principal) -> Arc<ProviderRegistry>` using
   `NativeCredentialStore::try_new` + `StaticTokenAuthenticator`, and
   `fn token_with_exp(exp: u64) -> Principal` carrying `claims =
   serde_json::json!({"exp": exp})`. Add `fn authenticated_plan() ->
   RouteSecurityPlan` (cookie source) and `fn unix_now_secs() -> u64` via
   `camel_api::clock::wall_now()`.
3. Wrap every test body with one wrapper `async fn run_bounded(fut:
   impl Future<Output = ()>)`: add a helper `fn real_time_watchdog() ->
   tokio::sync::oneshot::Receiver<()>` that spawns a `std::thread` running
   `std::thread::sleep(Duration::from_secs(15)); let _ = tx.send(());` with a
   `// allow-test-sleep: real-time watchdog independent of paused tokio clock`
   comment on the sleep line; `run_bounded` races exactly TWO arms with
   `tokio::select!`: `_ = watchdog_rx => panic!("connection test wall-clock
   timeout")` and `res = tokio::time::timeout(Duration::from_secs(180), fut)
   => res.expect("connection test virtual timeout")`. The future is moved
   into the timeout arm only (never duplicated). Every awaited oneshot/mpsc
   receive, spawned `JoinHandle`, connect, or lock in test bodies is wrapped
   AT THE CALL SITE in `tokio::time::timeout(Duration::from_secs(2), wait)`
   (real clock, after `resume()`); the outer `run_bounded` wrapper does NOT
   satisfy `lint-unbounded-wait`.
4. Add RED-baseline lifetime tests. Time-driven flow: establish readiness on
   the real clock (`wait_registry_len(reg, 1)`), then `tokio::time::pause()`,
   advance with explicit `tokio::time::advance`, assert registry removal
   (`wait_registry_len_paused`) BEFORE resuming the clock, then
   `tokio::time::resume()` before awaiting the client close frame under a 2 s
   real timeout.
   - `ws_exp_deadline_closes_1008_and_removes_registry`: token principal with
     `claims={"exp": unix_now_secs()+30}`, `Authenticated` plan, connect with
     cookie, wait registry len 1; pause, `advance(31s)`, assert
     `wait_registry_len_paused(reg, 0)` while still paused, resume; assert
     `recv_close(&mut client) == 1008`.
   - `ws_max_connection_lifetime_closes_1008_before_exp`: same token with
     `exp = unix_now_secs()+600`, URI suffix `?maxConnectionLifetimeMs=1000`,
     connect (101), wait len 1; pause, `advance(1100ms)`, assert
     `wait_registry_len_paused(reg, 0)` while paused, resume; assert close code
     1008.
   - `ws_no_deadline_keeps_connection_open`: principal with `claims =
     serde_json::Value::Null`, no `maxConnectionLifetimeMs`; connect, wait
     len 1; pause, `advance(60s)`, assert `wait_registry_len_paused(reg, 1)`
     still holds, resume; `send_broadcast(&uri, "still-open")`, assert
     `recv_text` returns `"still-open"` and registry len stays 1.
   - `ws_already_expired_admission_not_registered_and_closes_1008`: token
     `exp = unix_now_secs().saturating_sub(5)`; `connect_with` MUST return
     `Ok((mut client, 101))` (upgrade completes; no 403); assert
     `recv_close_watch_len(&mut client, &h.path_registry).0 == 1008` and the
     observed max registry length is 0 (never inserted).
   - `ws_exp_deadline_without_registry_closes_1008`: manual `WsAppState`
     with a dispatch entry (keep the receiver for readiness) and
     `path_policies` (`Authenticated` plan + providers) but NO `registries`
     entry; serve `dispatch_handler` on a real `127.0.0.1:0` listener; connect
     with token `exp = unix_now_secs()+30` (101); before pausing, send one
     client Text frame and await its delivery on the dispatch receiver under a
     bounded real timeout (handler-side readiness: proves `ws_handler`
     computed the monotonic deadline, registered, and entered the read loop);
     then pause, advance 31 s; note this state has NO registry so no
     registry-removal assertion applies; yield a bounded number of times to
     let the handler run its close decision, resume, and assert close 1008
     (the no-registry fallback still signals the writer through the gate).
   - `ws_exp_deadline_fires_while_route_channel_blocked`: manual
     `WsAppState` like `ws_upgrade_authorization_test.rs::ws_state_with`
     except the dispatch channel is `mpsc::channel::<ExchangeEnvelope>(1)`
     pre-filled with one `ExchangeEnvelope` whose receiver is kept alive and
     never drained; insert `WsConnectionRegistry` under `PATH`, `path_configs`
     entry, `path_policies` with `Authenticated` plan + providers, and set
     `let counter = Arc::new(InFlightGauge::new());
     state.in_flight.set(Arc::clone(&counter));`. Serve `dispatch_handler` on
     a real `127.0.0.1:0` listener with `#[tokio::test]` (current-thread
     runtime). Connect with the exp token, wait registry len 1, send one
     client Text frame, yield until `counter.total() == 1`, assert a clone of
     the dispatch sender from `state.dispatch.read()` has `capacity() == 0`,
     then pause/advance 31 s, assert wait_registry_len_paused 0 while paused,
     resume, assert close 1008, and assert `counter.total() == 0` (the pending
     dispatch send future was dropped and its claim released).
   Every test finishes by calling `h.consumer.stop().await.unwrap()` (or
   aborts the manual-state server task) before returning.
5. Run at baseline and record per-test RED/GREEN outcomes. RED MUST be:
   exp-deadline, max-lifetime, already-expired, no-registry-expiry,
   blocked-dispatch. GREEN guard: no-deadline.

**Tests:** (executable spec; command `cargo test -p camel-component-ws --test ws_connection_lifetime_test <filter>` per test)
- `ws_exp_deadline_closes_1008_and_removes_registry` — real harness, `Authenticated` plan, token `exp=now+30` → connect, pause/advance 31 s → assert close 1008, registry len 0 → expected: RED at baseline, PASS after Task 2.5.
- `ws_max_connection_lifetime_closes_1008_before_exp` — URI `?maxConnectionLifetimeMs=1000`, token `exp=now+600` → connect, pause/advance 1.1 s → assert close 1008, len 0 → expected: RED at baseline, PASS after Tasks 2.1+2.5.
- `ws_no_deadline_keeps_connection_open` — no `exp`, no max lifetime → pause/advance 60 s, broadcast `"still-open"` → assert len 1 and text delivered → expected: GREEN guard at baseline and after.
- `ws_already_expired_admission_not_registered_and_closes_1008` — token `exp=now-5` → connect returns 101, close 1008, and in-crate `verify_binding_and_register` refuses without insert (registry len 0) → expected: RED at baseline (admitted/registered/open), PASS after Task 2.4.
- `ws_exp_deadline_without_registry_closes_1008` — manual state without `registries` entry, token `exp=now+30` → connect 101, pause/advance 31 s → assert close 1008 → expected: RED at baseline, PASS after Task 2.5.
- `ws_exp_deadline_fires_while_route_channel_blocked` — full capacity-1 dispatch channel, `InFlightGauge` barrier, token `exp=now+30` → assert close 1008, registry len 0, AND `counter.total() == 0` (claim released when the pending send future drops) → expected: RED at baseline, PASS after Task 2.5.

**Acceptance:**
- `cargo test -p camel-component-ws --test ws_connection_lifetime_test --no-run` exits 0 at baseline.
- Baseline transcript recorded with the RED/GREEN split above.
- `cargo fmt --check --all` exits 0 and `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-test-sleep`, `cargo xtask lint-unbounded-wait`, `cargo xtask lint-no-free-port` exit 0 with no new ratchet findings.

- [ ] 1.1

### Task 1.2: Core policy-swap and per-frame red-first tests

**Files:**
- `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs` (modified)

**Steps:**
1. Add helper `async fn remove_policy(state: &WsAppState, path: &str)`
   (acquires `state.dispatch.write().await`, removes `path` from
   `state.path_policies`, drops the guard) and helper `async fn swap_policy(state:
   &WsAppState, path: &str, ctx: SecurityContext) -> bool` (first version:
   acquires `state.dispatch.write().await`, inserts `ctx` into
   `state.path_policies`, drops the guard, returns true; Task 2.2 replaces the
   body with `state.publish_path_policy(path, ctx).await`), plus `fn
   public_plan() -> RouteSecurityPlan`. Add fixtures: `fn authorized_role_plan(required: &[&str]) -> RouteSecurityPlan`
   calling `RolePolicy::new(required.iter().map(|s| (*s).to_string()).collect(),
   true)` inside `AccessMode::Authorized`; `fn authorized_plan_with(policy:
   Arc<dyn SecurityPolicy>) -> RouteSecurityPlan` (cookie source, provider
   `PROVIDER`); `fn sec_ctx(plan, providers, policy) -> SecurityContext`
   (`SecurityContext::from_arc(policy).with_plan(plan).with_providers(providers)`);
   a second token principal `principal_with_role("otro")` plus a provider
   registry holding both tokens (`TOKEN_NO_ROLE`, `TOKEN_ROLE`); and the
   add `state: WsAppState` and `route_rx: mpsc::Receiver<ExchangeEnvelope>` to
   `Harness` (and `start_harness_with` returns both) at their first use here;
   add the
   signalling wrapper `struct SignallingPolicy { tag: String, evaluated:
   mpsc::UnboundedSender<(String, AuthorizationDecision)>, inner:
   Arc<dyn SecurityPolicy> }` implementing `SecurityPolicy`: `evaluate`
   awaits `self.inner.evaluate(exchange, auth)`, sends `(tag, decision.clone())`
   when Ok, and returns the inner result unchanged — used to observe a REAL
   `RolePolicy` decision barrier.
2. Add tests; every swap goes through `swap_policy(&h.state, PATH, new_ctx)`
   (never hold the dispatch write guard in the test around the call):
   - `ws_policy_swap_to_stricter_role_closes_1008`: admit Authorized
     `authorized_role_plan(&["otro"])` with `TOKEN_ROLE`, wait registry len 1;
     anchor the tick boundary: pause time, swap to an equivalent plan whose
     `Authorized` policy is `SignallingPolicy { tag: "align", inner:
     Arc::new(authorized_role_policy(&["otro"])) }`, advance in 100 ms steps
     until the evaluated signal `"align"` with `Granted` arrives (tick T0
     observed); immediately swap to a stricter plan whose `Authorized` policy
     is `SignallingPolicy { tag: "deny", inner: Arc::new(
     authorized_role_policy(&["admin"])) }` (REAL `RolePolicy` evaluating the
     token without `admin` and returning `Denied`); advance 500 ms in 100 ms
     steps and assert the socket is still open and no `"deny"` decision
     signal arrived; advance up to 1.5 s after T0 and assert the `"deny"`
     signal carried `Denied` (real role policy denial barrier), the
     connection closed with code 1008, and registry len 0.
   - `ws_policy_swap_public_to_protected_closes_1008`: admit under
     `public_plan()` (no carrier), swap to `authenticated_plan()`, advance
     1.2 s, assert close 1008 and len 0.
   - `ws_policy_binding_change_closes_1008`: admit under protected plan with
     `provider_ref = Some(PROVIDER)`; swap to a plan with
     `provider_ref = Some("other-provider")` with an equivalent provider
     entry present → assert close 1008, len 0; second case: same provider,
     `audience_binding` changes from empty to non-empty → close 1008; third
     case: `audience_binding` audiences/issuers reordered only → assert still
     open and registry len 1 after a tick and broadcast delivered.
   - `ws_effective_audience_binding_tightening_closes_1008`: provider entry
     has `audience_binding: Some(AudienceBinding { audiences:
     vec!["api".into()], issuers: vec!["iss".into()] })`; admit under plan
     with `audience_binding: Some(AudienceBinding { audiences: vec![],
     issuers: vec![] })` (Some(empty) suppresses fallback); swap to plan with
     `audience_binding: None`; advance 1.2 s; assert close 1008, len 0.
   - `ws_protected_absent_protected_keeps_connection_open`: admit protected;
     remove `state.path_policies` entry via the `remove_policy` helper;
     advance 1.2 s; assert still
     open and len 1; reinsert identical context (clone of the same `SecCtx`);
     advance 1.2 s; assert still open and broadcast delivered.
   - `ws_equivalent_policy_swap_keeps_connection_open`: admit Authorized
     `authorized_role_plan(&["otro"])`; swap to a fresh equivalent
     `authorized_role_plan(&["otro"])` sharing the SAME provider registry Arc;
     advance 1.2 s; assert open, len 1, broadcast delivered.
   - `ws_absent_policy_entry_does_not_close`: managed path established
     connection; remove policy entry via `remove_policy`; advance 1.2 s;
     assert open and len 1.
   - `ws_per_frame_denial_keeps_socket_open`: Authorized plan whose policy
     grants on empty body and denies non-empty body (content-dependent
     `ContentPolicy` fixture); connect (101), len 1; send client Text
     `"deny-me"`; read routed `Exchange` from `harness.route_rx`; call the
     same plan policy's `evaluate` with `AuthContext { principal:
     &camel_auth::read_carrier(&exchange).expect("carrier"), transport:
     TransportId::Ws }` and assert `AuthorizationDecision::Denied`; then
     `send_broadcast` and assert `recv_text` returns the broadcast and len 1.
3. Baseline RED/GREEN split (record exact transcript): RED MUST be
   `ws_policy_swap_to_stricter_role_closes_1008`,
   `ws_policy_swap_public_to_protected_closes_1008`,
   `ws_policy_binding_change_closes_1008`,
   `ws_effective_audience_binding_tightening_closes_1008`. GREEN guards MUST
   PASS at baseline: `ws_protected_absent_protected_keeps_connection_open`,
   `ws_equivalent_policy_swap_keeps_connection_open`,
   `ws_absent_policy_entry_does_not_close`,
   `ws_per_frame_denial_keeps_socket_open`.

**Tests:** (executable spec; command per test filter)
- `ws_policy_swap_to_stricter_role_closes_1008` — setup above → assert open
  and no deny signal through T0+500 ms, deny signal `Denied` from the real
  `RolePolicy` and close 1008 by T0+1.5 s, len 0 → expected: RED at baseline,
  PASS after Task 2.7.
- `ws_policy_swap_public_to_protected_closes_1008` — Public → Authenticated →
  assert close 1008, len 0 → expected: RED at baseline, PASS after Task 2.7.
- `ws_policy_binding_change_closes_1008` — provider_ref/audience tightening
  closes; reordered audience stays open → expected: RED at baseline, PASS
  after Task 2.7.
- `ws_effective_audience_binding_tightening_closes_1008` — Some(empty) to
  None inheriting non-empty provider binding → assert close 1008 → expected:
  RED at baseline, PASS after Task 2.7.
- `ws_protected_absent_protected_keeps_connection_open` — assert open through
  removal/restore and broadcast delivered → expected: GREEN at baseline;
  PASS after (binding retained).
- `ws_equivalent_policy_swap_keeps_connection_open` — assert open, len 1,
  broadcast delivered → expected: GREEN at baseline; PASS after.
- `ws_absent_policy_entry_does_not_close` — assert open, len 1 → expected:
  GREEN at baseline; PASS after.
- `ws_per_frame_denial_keeps_socket_open` — policy returns Denied on routed
  Exchange; socket open, len 1, broadcast received → expected: GREEN at
  baseline; PASS after.

**Acceptance:**
- Baseline transcript recorded with the four RED tests and four GREEN guards above.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- Lint trio (`lint-test-sleep`, `lint-unbounded-wait`, `lint-no-free-port`) exit 0.

- [ ] 1.2

### Task 1.3: Provider-only, managed/legacy and registration red-first tests

**Files:**
- `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs` (modified)

**Steps:**
1. Add fixtures: `struct GatedTokenAuthenticator { entered:
   mpsc::UnboundedSender<()>, release: Arc<tokio::sync::Semaphore>, principal:
   Principal }` implementing `TokenAuthenticator` (send entered, acquire one
   permit on release, return principal clone); `fn gated_provider_registry(provider:
   &str, authenticator: Arc<dyn TokenAuthenticator>, audience:
   Option<AudienceBinding>) -> Arc<ProviderRegistry>`; `fn
   plan_with_provider(provider: &str, audience: Option<AudienceBinding>) ->
   RouteSecurityPlan` (Authenticated, cookie source, `audience_binding:
   audience`). Helper `remove_policy` and `swap_policy` are defined in Task
   1.1/1.2; `swap_policy` owns its guard, so tests never hold
   `dispatch.write()` across a `swap_policy` call.
2. Add tests:
   - `ws_provider_only_change_identical_plan_closes_1008`: (a) admit under
     protected plan with registry R1 whose entry E1 has audience binding
     `Some({audiences:["api"], issuers:["iss"]})`; publish via `swap_policy`
     a context whose `plan` fields are byte-identical but whose `providers` is
     a fresh registry R2 with the same provider name and entry E2 tighter
     audience; advance 1.2 s; assert close 1008 and len 0. (b) On a fresh
     harness admitted under R1, call `r1.register(PROVIDER, ProviderEntry {
     authenticator: Arc::new(StaticTokenAuthenticator::new(store)), audience_binding:
     Some(tighter) })` on the SAME registry Arc with NO publication; advance
     1.2 s; assert close 1008 and len 0.
   - `ws_provider_change_during_auth_refuses_registration`: real harness with
     gated authenticator; start `connect_with` in a task, await the `entered`
     barrier, read the current `ProviderRegistry` from `state.path_policies`
     and call `providers.register(PROVIDER, ProviderEntry { authenticator:
     Arc::new(StaticTokenAuthenticator::new(store)), audience_binding: Some(
     tighter) })`, release the gate, await handshake (101 allowed or rejection
     accepted only if `Err(403)`? the spec requires 1008 close here: require
     `Ok((mut stream, 101))`), then `recv_close_watch_len` returns code 1008
     and max observed registry len 0.
   - `ws_legacy_path_publication_marks_managed`: manual `WsAppState` with
     dispatch entry, a `WsConnectionRegistry` in `registries`, no
     `path_policies` entry; a new upgrade passes through (Public parity,
     connection allowed/no 401/403) then close it; call `swap_policy` to
     publish a protected plan (Task 2.2 updates helper to
     `publish_path_policy`), then `remove_policy`; a new upgrade MUST return
     `Err(403)` with registry len 0; call `h.state.publish_path_policy("/no-such-path",
     ctx).await` and assert it returns `false` and `path_policies` has no entry
     for that path (guarded in Task 2.2; skip that call at baseline with a
     comment marking it for Task 2.2).
   - `ws_managed_path_missing_plan_rejects_new_admission`: start a REAL
     harness via `start_harness_with` with a security context (so
     `finish_start` publishes the binding and sets `policy_managed` on the
     path registry), wait registry len 1; disconnect/keep dispatch reachable:
     call `remove_policy(&h.state, PATH)` directly (leaves dispatch entry and
     managed registry in place); a new upgrade MUST return `Err(403)` and the
     registry len stays 0 for the refused attempt; a legacy control path
     (dispatch entry with an unmanaged registry and no policy entry ever) not
     published from `finish_start` still passes through as Public.
   - `ws_policy_admission_snapshot_mismatch_refuses_registration`: real harness
     with gated authenticator; start `connect_with` in a task, await `entered`;
     while authentication is paused call `swap_policy(&h.state, PATH,
     stricter_ctx).await` (this helper acquires and releases the dispatch
     write guard itself; NEVER hold the guard across the call); release auth;
     require `Ok((mut stream, 101))`; `recv_close_watch_len` returns code 1008
     and max observed registry len 0.
3. Baseline RED/GREEN: all five tests MUST FAIL RED at baseline (at baseline
   the socket stays open/registers or the 403/close expectations fail;
   gated-auth tests fail by bounded barrier/close timeout, never hang).

**Tests:** (executable spec; command per test filter)
- `ws_provider_only_change_identical_plan_closes_1008` — two cases (different
  registry, in-place `register`) → assert close 1008, len 0 → expected: RED at
  baseline, PASS after Task 2.7.
- `ws_provider_change_during_auth_refuses_registration` — gated auth, entry
  replaced before registration → assert 101 then close 1008, max len 0 →
  expected: RED at baseline, PASS after Task 2.6.
- `ws_legacy_path_publication_marks_managed` — legacy passes; publish marks
  managed; removal → new upgrade 403, len 0; unbound `publish_path_policy`
  returns false and writes nothing → expected: RED at baseline, PASS after
  Tasks 2.2+2.6.
- `ws_managed_path_missing_plan_rejects_new_admission` — real `finish_start`
  managed path, plan removed → 403/no insert; legacy pass-through → expected:
  RED at baseline, PASS after Tasks 2.2+2.6.
- `ws_policy_admission_snapshot_mismatch_refuses_registration` — swap policy
  during auth (helper owns guard) → 101 then close 1008, max len 0 → expected:
  RED at baseline, PASS after Task 2.6.

**Acceptance:**
- Baseline transcript recorded (all five RED, bounded failures).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- Lint trio exits 0.

- [ ] 1.3

### Task 1.4: Evaluation episode, supersession and revocation red-first tests

**Files:**
- `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs` (modified)

**Steps:**
1. Reuse `SignallingPolicy` from Task 1.2; define the gated policy fixture
   `struct GatedPolicy { tag: String, entered: mpsc::UnboundedSender<String>,
   release: Arc<tokio::sync::Semaphore>, decision: AuthorizationDecision }`
   implementing `SecurityPolicy` (`evaluate` sends `self.tag.clone()` on
   `entered`, acquires one permit on `self.release`, returns
   `Ok(self.decision.clone())`). Add `struct FlipPolicy { allow:
   Arc<std::sync::atomic::AtomicBool>, evaluated:
   mpsc::UnboundedSender<bool> }` implementing `SecurityPolicy`:
   sends the current `allow` value on `evaluated` after each evaluation and
   grants when `allow` is true, denies when false. Add `struct
   RecordingMetrics { errors: Arc<std::sync::Mutex<Vec<(String, String)>>> }`
   implementing `camel_api::MetricsCollector` (no-op other methods,
   `increment_errors` pushes), wrapped in `struct RecordingRuntime { metrics:
   Arc<RecordingMetrics> }` implementing
   `camel_component_api::RuntimeObservability` returning the metrics collector
   and `NoOpHealthCheckRegistry`; add a harness variant
   `start_harness_with_runtime(uri_suffix, mutate, ctx, runtime)` or
   construct the consumer directly with `Arc<RecordingRuntime>`. For warn
   capture use `tracing_subscriber::registry()` with a collecting layer as in
   existing `lib.rs` tests, installed via
   `tracing::subscriber::set_default` for the test.
2. Add tests:
   - `ws_policy_stale_grant_completing_before_superseding_tick_discarded`:
     admit under granting plan; swap to gated plan A (`tag: "A"`, decision
     Granted) created with ZERO permits available; advance 100 ms steps until
     A's entry barrier arrives (A is parked, cannot finish before
     publication); publish plan B (immediate denying `SignallingPolicy`
     around `RolePolicy(["admin"])`); now release ONE permit to A so A
     completes `Granted` after B is published but BEFORE any next tick; do
     NOT advance the clock; await (bounded yield loop on paused clock) B's
     deny decision signal and assert the connection closes 1008 with registry
     len 0 before any tick occurs (if the stale A grant were applied or the
     handler waited for a tick, this fails).
   - `ws_policy_eval_timeout_closes_1008`: admit under granting Authorized
     plan; swap to `GatedPolicy` with `tag = "stuck"`, `entered`, `release`, and `decision = Granted` with NO permits
     available; await `entered == "stuck"`; pause clock; advance 1.5 s and
     assert still open (inside episode budget); advance to 2.2 s total since
     the first differing tick (use 100 ms steps) and assert close 1008, len 0;
     release/drop the gate at end.
   - `ws_policy_swap_during_pending_eval_uses_latest_plan`: admit under
     granting plan; swap to gated plan A (`tag: "A"`, decision Granted) and
     await entry `"A"`; swap to plan B using a gated policy `tag: "B"` with
     decision Denied; advance 1.1 s (one tick) so supersession is observed;
     release A's permit (stale grant) and, if B is gated, release B's permit;
     assert B's entry was observed, connection closes 1008, len 0 (a stale A
     grant never keeps it open).
   - `ws_provider_change_while_eval_pending_closes_1008`: admit under granting
     plan on registry R; swap to gated stuck plan A; await entry; call
     `r.register(PROVIDER, ProviderEntry { authenticator:
     Arc::new(StaticTokenAuthenticator::new(store)), audience_binding:
     Some(tighter) })` while A is parked; release A's permit; advance a tick;
     assert close 1008 and len 0.
   - `ws_public_plan_published_just_before_episode_expiry_keeps_socket_open`:
     admit under protected plan; swap to gated stuck plan A and await entry
     (episode deadline at entry_tick+2 s); advance to 1.9 s after the episode
     start (before expiry), publish a `Public` plan via `swap_policy`;
     advance past the episode deadline (e.g. 0.3 s) WITHOUT relying on a new
     tick; assert the socket stays open, registry len 1, the episode cleared
     (no later spurious revoke), and a broadcast is delivered.
   - `ws_policy_revert_to_previously_granting_plan_reevaluates`: admit under
     an Authorized plan whose policy is `FlipPolicy` with `allow = true`
     (granting); drain/ignore the admission evaluation signal. Swap to a
     gated plan B configured to GRANT if polled to completion; advance one
     tick and await B's entry barrier ("B"). Set `allow = false`; swap back
     to the ORIGINAL plan context (same `FlipPolicy` `Arc` and same plan
     fields as the original granted plan). Release B's permit so B grants IF
     polled to completion, but do NOT require B to finish (Task 2.8 may
     correctly cancel the superseded B evaluation before completion). Advance
     ticks and assert: `FlipPolicy` receives a NEW evaluation signal with
     value `false` (the reverted plan was actually re-evaluated), the
     connection closes with code 1008 before the shared episode deadline
     (bounded step loop), and registry len 0. Do not accept a timeout close
     or rely on B's decision.
   - `ws_policy_episode_budget_not_extended_by_repeated_supersession`: admit
     under granting plan; pause time; swap to gated plan A (never permit),
     advance until `entered == "A"` (barrier T1, episode starts); immediately
     swap to gated plan B then immediately to gated plan C (both never
     permit); advance until `entered == "C"` (barrier: C entered at the next
     tick, strictly before T1+2 s); immediately swap to gated plan D (never
     permit) and advance in 100 ms steps; assert the connection closes 1008
     within 2.3 s of T1 (shared episode deadline, not T2/C/D+2 s). Do not
     release any permit.
   - `ws_absent_plan_during_pending_eval_keeps_socket_open`: admit under
     granting plan; swap to gated plan A; await entry; remove the
     `path_policies` entry (via `remove_policy`); advance 1.1 s tick (must not
     revoke from missing snapshot); release A with Granted decision; advance
     another tick; assert connection stays open, registry len 1, and a
     broadcast is delivered.
   - `ws_lifetime_deadline_fires_during_pending_policy_eval`: start the
     harness with URI suffix `?maxConnectionLifetimeMs=2500` (monotonic
     configured lifetime, no wall-clock `exp` jitter), granting Authorized
     plan, `Authenticated`-free admission; pause time; swap to an equivalent
     plan whose policy is `SignallingPolicy { tag: "align", inner:
     Arc::new(RolePolicy(["otro"])) }` and advance 100 ms steps until the
     `(align, Granted)` signal arrives (tick T0 anchored); immediately swap
     to a gated stuck plan A (no permit); advance 100 ms steps until
     `entered == "A"` (episode starts at the next tick, strictly before the
     2.5 s lifetime); assert the socket is still open immediately after the
     entry; advance in 50 ms steps and assert close 1008 within 1.0 s of the
     entry, strictly before the 2 s episode deadline, and registry len 0;
     evaluator remains parked (no permit released).
   - `ws_policy_revocation_records_metric_and_warn`: admit under Authorized
     `RolePolicy(["otro"])`; swap to `RolePolicy(["admin"])`; advance tick;
     assert close 1008, len 0, `RecordingMetrics.errors` contains an entry
     whose second element is `"e:ws:authz"`, and captured tracing events
     contain a `WARN` record mentioning the path/connection and no principal
     claims (assert the event text does not contain the subject value).
3. Baseline RED/GREEN: all ten MUST FAIL RED at baseline (barrier timeout /
   no close / no metric); bounded wrappers keep failures fast. In every
   paused-clock policy test that expects closure, assert
   `wait_registry_len_paused(reg, 0)` while still paused BEFORE resuming to
   read the close frame; keep-open tests (equivalent swap, absent entry,
   protected-absent-protected, absent-plan-during-eval, Public-before-expiry)
   assert the connection remains open and registered instead.

**Tests:** (executable spec; command per test filter)
- `ws_policy_stale_grant_completing_before_superseding_tick_discarded` — A
  completes Granted after B was published but before B's tick; assert stale
  grant discarded, B deny signal, close 1008, len 0 → expected: RED at
  baseline, PASS after Task 2.8.
- `ws_public_plan_published_just_before_episode_expiry_keeps_socket_open` —
  Public published at 1.9 s of a 2 s episode; timer fires; assert open, len 1,
  broadcast delivered → expected: RED at baseline, PASS after Task 2.8.
- `ws_policy_revert_to_previously_granting_plan_reevaluates` — FlipPolicy
  signal observes re-evaluation `false` (B may be cancelled, not required to
  finish), closes 1008 before episode deadline, len 0 → expected: RED at
  baseline, PASS after Task 2.8.
- `ws_policy_eval_timeout_closes_1008` — park evaluator, assert open at 1.5 s,
  close 1008 by 2.2 s since first tick → expected: RED at baseline, PASS after
  Tasks 2.7-2.8.
- `ws_policy_swap_during_pending_eval_uses_latest_plan` — A gated grant, B
  gated deny, tick, release A (and B), assert B entered and close 1008 →
  expected: RED at baseline, PASS after Task 2.8.
- `ws_provider_change_while_eval_pending_closes_1008` — register on same
  registry during parked eval → assert close 1008 → expected: RED at baseline,
  PASS after Tasks 2.7-2.8.
- `ws_policy_episode_budget_not_extended_by_repeated_supersession` — A
  entered at T1, C entered at next tick before T1+2 s, D published, no
  permits; assert close 1008 within 2.3 s of T1 → expected: RED at baseline,
  PASS after Task 2.8.
- `ws_absent_plan_during_pending_eval_keeps_socket_open` — remove entry while
  A gated, release A as Granted, two ticks → assert open, len 1, broadcast →
  expected: RED at baseline (entry barrier), PASS after Task 2.8.
- `ws_lifetime_deadline_fires_during_pending_policy_eval` — monotonic
  `maxConnectionLifetimeMs=2500` anchored via `align` tick T0; stuck eval A
  entered at the next tick before lifetime expiry; assert open at entry,
  close 1008 within 1.0 s of entry (strictly before the 2 s episode), len 0 →
  expected: RED at baseline, PASS after Tasks 2.5+2.8.
- `ws_policy_revocation_records_metric_and_warn` — stricter swap → assert
  close 1008, `e:ws:authz` recorded, warn event without subject → expected:
  RED at baseline, PASS after Task 2.7.

**Acceptance:**
- Baseline transcript recorded (all ten RED, bounded failures).
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- Lint trio exits 0.

- [ ] 1.4

## camel-component-ws implementation

### Task 2.1: `maxConnectionLifetimeMs` option and config unit tests

**Files:**
- `crates/components/camel-ws/src/config.rs` (modified)
- `crates/components/camel-ws/README.md` (modified, option row only; prose in Task 3.1)

**Steps:**
1. Add `pub max_connection_lifetime_ms: Option<u64>` to `WsConfig` AND add
   `max_connection_lifetime_ms: None` to its explicit `Default` impl; add
   `#[uri_param(name = "maxConnectionLifetimeMs", default = "0", desc =
   "Maximum connection lifetime in milliseconds (0 = unlimited)")] pub
   max_connection_lifetime_ms: u64` to `WsUriConfig`; add `pub
   max_connection_lifetime: Duration` to `WsEndpointConfig`; extend
   `Default` with `Duration::ZERO` and `Debug` with the field.
2. In `WsEndpointConfig::from_uri`, parse `maxConnectionLifetimeMs` as `u64`
   (error `CamelError::InvalidUri("maxConnectionLifetimeMs must be an
   unsigned integer, got '{raw}'")`) into `Duration::from_millis`; in
   `WsConfig::build_endpoint_config`, apply `Some(v)` override as
   `Duration::from_millis(v)`.
3. Update `uri_options_count_parity` to 15. Add unit tests
   `from_uri_parses_max_connection_lifetime_ms` (1000 → 1 s, absent → ZERO),
   `from_uri_rejects_invalid_max_connection_lifetime_ms`, and
   `component_config_overrides_max_connection_lifetime_ms` (TOML
   `max_connection_lifetime_ms = 2500` over URI 1000 → 2500 ms).
4. Add `| \`maxConnectionLifetimeMs\` | \`0\` | Maximum connection lifetime in milliseconds (\`0\` disables) |` to the README URI parameter table.

**Tests:**
- `from_uri_parses_max_connection_lifetime_ms`, `from_uri_rejects_invalid_max_connection_lifetime_ms`, `component_config_overrides_max_connection_lifetime_ms`, `uri_options_count_parity` via `cargo test -p camel-component-ws --lib config::` → assert parsed values, error, metadata count 15.

**Acceptance:**
- `cargo test -p camel-component-ws --lib config::` passes.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.

- [ ] 2.1

### Task 2.2: Registry private state, `publish_path_policy`, managed marker

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)
- `crates/components/camel-ws/tests/ws_connection_lifetime_test.rs` (modified: `swap_policy` helper)

**Steps:**
1. Add private fields to `WsConnectionRegistry`: `max_connection_lifetime:
   std::sync::RwLock<Duration>` (init `Duration::ZERO`), `policy_managed:
   AtomicBool` (init false). Add `pub(crate) fn
   set_max_connection_lifetime(&self, d: Duration)`, `pub(crate) fn
   set_policy_managed(&self, v: bool)`, `pub(crate) fn is_policy_managed(&self)
   -> bool`; recover poisoned RwLock via `into_inner`. The
   `max_connection_lifetime` getter is introduced in Task 2.4 at first use.
2. In `WsConsumer::finish_start`, inside the dispatch write guard BEFORE any
   insertion: `self.registry.set_max_connection_lifetime(self.cfg.inner.max_connection_lifetime);`
   and `self.registry.set_policy_managed(self.security_ctx.is_some());`.
3. Add `#[must_use] pub async fn publish_path_policy(&self, path: &str, ctx:
   camel_component_api::SecurityContext) -> bool` on `WsAppState`: acquire
   `let table = self.dispatch.write().await;`; if `table.get(path).is_none()`
   return `false`; read `self.registries.get(path).map(|e|
   Arc::clone(e.value()))`, return `false` if absent; call `if
   !registry.is_policy_managed() { registry.set_policy_managed(true); }`;
   `self.path_policies.insert(path.to_string(), ctx)`; return `true`. No
   `.await` after acquiring the guard.
4. Replace the body of `swap_policy` in `ws_connection_lifetime_test.rs` with
   `state.publish_path_policy(path, ctx).await` and assert it returns true at
   bound call sites. Add `ws_legacy_path_publication_marks_managed`'s unbound
   `publish_path_policy` assertion (false, no map entry). Do NOT route
   `ws_managed_path_missing_plan_rejects_new_admission` through
   `publish_path_policy`: that fixture must prove the `finish_start` managed
   marker independently.
5. Add in-crate unit tests:
   `publish_path_policy_returns_false_on_unbound_path` (empty dispatch →
   false, `path_policies` len 0);
   `publish_path_policy_returns_false_when_registry_missing` (dispatch entry
   present but no `registries` entry → false, `path_policies` len 0, no plan
   written);
   `publish_path_policy_marks_registry_managed` (dispatch + registry inserted,
   call → true, `is_policy_managed()` true, plan stored);
   `publish_path_policy_waits_for_dispatch_write_guard` (`#[tokio::test]`
   current-thread: hold `let guard = state.dispatch.write().await;`; create a
   `oneshot::channel`; spawn a task that sends `started_tx` then awaits
   `state_for_task.publish_path_policy(PATH, ctx)`; await the barrier with
   `tokio::time::timeout(Duration::from_secs(2), started_rx).await.expect(
   "started timeout").expect("started signal")` — in the current-thread
   runtime the spawned task continues synchronously after the oneshot send
   until its first await inside `publish_path_policy`, which is the contended
   `dispatch.write().await`, so it is parked there; assert
   `!handle.is_finished()` and `state.path_policies.get(PATH).is_none()`;
   drop `guard`; await the join with
   `tokio::time::timeout(Duration::from_secs(2), handle).await.expect("join
   timeout").expect("task not panicked")` and assert it is `true`, then assert
   `state.path_policies.get(PATH).is_some()`);
   `set_max_connection_lifetime_stores_value` (set 2500 ms on a fresh
   registry and assert the private `max_connection_lifetime` read-back
   through the `RwLock` is 2500 ms; default is zero).

**Tests:**
- In-crate `#[tokio::test]` tests above via `cargo test -p camel-component-ws --lib publish_path_policy`.
- `ws_legacy_path_publication_marks_managed` now exercises the helper.

**Acceptance:**
- `cargo test -p camel-component-ws --lib publish_path_policy` passes.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `WsPathConfig` and `WsAppState` field sets unchanged (grep struct definitions); `WsConnectionRegistry` public methods unchanged and `publish_path_policy` is the only new public item.

- [ ] 2.2

### Task 2.3: CloseGate and generic writer

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Add constant `WS_CONTROL_CLOSE_DEADLINE: Duration =
   Duration::from_secs(1)` (the policy interval constant is introduced in
   Task 2.5 where it is first used).
2. Add private `struct CloseGate { state: std::sync::Mutex<CloseGateState> }`
   with `#[derive(Default)] struct CloseGateState { closed: bool,
   write_in_flight: bool, closed_during_write: bool }` and methods
   `try_begin_write(&self) -> bool` (lock; if closed return false; set
   write_in_flight = true; true), `end_write(&self)` (sets write_in_flight
   false), `close(&self) -> bool` (lock; if !closed set closed = true and
   `closed_during_write = write_in_flight`; return `closed_during_write`),
   `was_writing_at_close(&self) -> bool` (lock; return
   `closed_during_write`), `is_closed(&self) -> bool`. Recover poisoned mutex
   via `into_inner`. Add `struct CloseSignal { code: u16, reason: String }`.
   The gate preserves the decision: the writer consults
   `gate.was_writing_at_close()` when it handles the signal, so a send that
   completes between gate closure and signal delivery still disconnects
   without a close frame.
3. Add generic `async fn run_ws_writer<S>(mut sink: S, mut out_rx:
   mpsc::Receiver<WsMessage>, mut close_rx: mpsc::Receiver<CloseSignal>, gate:
   Arc<CloseGate>) where S: futures::Sink<WsMessage> + Unpin, S::Error:
   std::fmt::Display`. Loop with `tokio::select! { biased; sig =
   close_rx.recv() => idle close arm, msg = out_rx.recv() => data arm }`:
   - `close_rx.recv()` returns `Option<CloseSignal>`: on `None` (close
     sender dropped) disable the close arm and keep draining `out_rx` so
     queued control frames (idle 1000, 1009, stop 1001) are still written
     before exit; on `Some(sig)` run the close arm.
   - `out_rx.recv()` returns `None` -> queue drained, drop the sink and
     return normally (existing writer behavior).
   - data arm: call `gate.try_begin_write()`; when false drop `msg` and
     `continue` (the gate stopped it; the biased close arm will deliver the
     signal); when true create ONE pinned send future
     `let send = sink.send(msg); tokio::pin!(send);` and loop on it: while
     `close_open`, `tokio::select! { biased; sig = close_rx.recv() => match sig
     { Some(sig) => { gate.end_write(); return dropping the sink without
     sending a close frame; }, None => { close_open = false; /* EOF: keep the
     SAME pinned send future alive and continue the loop to await it */ } },
     res = &mut send => { gate.end_write(); if res.is_err() { log warn;
     return; } break; } }`; when `!close_open`, await `(&mut send).await` and
     handle completion/error the same way (no close arm). Never cancel the
     pinned send future on close-channel EOF. Preserve exit-on-send-error: a
     failed sink terminates the writer. If `gate.is_closed()` after a completed
     send, do NOT start another write; loop so the close signal is handled.
   - close arm (signal received): call `let _ = gate.close();` (idempotent;
     keeps the method used on the library path and records the in-flight
     outcome for signals delivered without a prior close), then check
     `gate.was_writing_at_close()`; when true, return dropping the sink
     without sending any close frame (handles a send that completed between
     gate closure and signal delivery); when false, send
     `WsMessage::Close(Some(CloseFrame { code:
     CloseCode::from(sig.code), reason: sig.reason.into() }))` under
     `tokio::time::timeout(WS_CONTROL_CLOSE_DEADLINE, sink.send(close))`; log
     `warn!` on timeout/error; return (dropping the sink).
4. Wire `ws_handler`'s inline writer closure to `run_ws_writer(sink, out_rx,
   close_rx, gate.clone())` (temporary gate/close channel; full registry
   wiring in Task 2.4).
5. Add `#[cfg(test)]` gated `TestSink` implementing `futures::Sink<WsMessage>`
   with a Semaphore gate, and unit tests:
   - `gated_sink_idle_receives_1008_within_deadline`
   - `gated_sink_in_flight_write_aborts_without_close` (block data send on
     gate; send `CloseSignal{code:1008,reason:"test"}`; writer returns with no
     close frame and the blocked send abandoned; no `in_flight` field supplied
     by hand — the test blocks the sink)
   - `gated_sink_queued_data_not_written_with_close_signal_withheld` (close
     the gate directly, hold `close_rx` sender while the signal is NOT sent,
     enqueue a data message in `out_rx`; yield and assert no data message
     reaches the sink; then send `CloseSignal` and assert only the 1008 close
     is written)
   - `gated_sink_write_never_starts_after_gate_closed` (close gate, enqueue
     data, assert no message written)
   - `gated_sink_blocked_idle_close_disconnects_at_deadline` (sink blocks
     `poll_ready` on a permit; send idle close; pause clock/advance 1.1 s;
     assert writer returns and sink dropped without panic)
   - `gated_sink_send_completing_between_close_and_signal_disconnects_without_1008`
     (start a data write blocked on the sink permit; call `gate.close()` which
     returns true; release the sink permit so the send completes BEFORE the
     `CloseSignal` is sent; await until the sink recorded the data message;
     then send the `CloseSignal`; assert the writer returns, drops the sink,
     and wrote NO close frame because `gate.was_writing_at_close()` is true);
   - `gated_sink_send_error_exits_writer` (configure the test sink to return
     an error on send; enqueue two data messages; assert the writer task
     finishes and the second message is never sent — exit-on-send-error is
     pinned);
   - `gated_sink_close_eof_during_blocked_send_completes_write` (start a data
     send blocked on the sink permit; drop the close sender so the close
     channel reaches EOF while the send is pending; release the sink permit;
     assert the blocked data message is written to completion and a queued
     second message is drained normally, then writer exits on `out_rx` EOF).

**Tests:**
- The eight `gated_sink_*` unit tests above via `cargo test -p camel-component-ws --lib gated_sink`.
- Existing `cargo test -p camel-component-ws --lib` writer tests for 1009/stop.

**Acceptance:**
- `cargo test -p camel-component-ws --lib` passes.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.

- [ ] 2.3

### Task 2.4: Connection deadline helper, already-expired admission

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Add `pub(crate) fn max_connection_lifetime(&self) -> Duration` to
   `WsConnectionRegistry` (first use) and add `fn
   connection_lifetime_deadline(carrier: Option<&AuthenticatedPrincipal>,
   max_lifetime: Duration) -> Option<tokio::time::Instant>` using only
   checked/saturating arithmetic: `let now = tokio::time::Instant::now();`
   start with `let mut deadline = if max_lifetime > Duration::ZERO {
   now.checked_add(max_lifetime) } else { None };`; when `carrier` claim
   `claims.get("exp")` is a `serde_json::Value` with `as_u64()` Some, compute
   `let Some(exp_wall) = camel_api::clock::UNIX_EPOCH.checked_add(
   Duration::from_secs(exp))` else no token bound; `let remaining =
   exp_wall.duration_since(camel_api::clock::wall_now())
   .unwrap_or(Duration::ZERO)`; `let Some(token_deadline) =
   now.checked_add(remaining)` else no token bound; `deadline =
   Some(deadline.map_or(token_deadline, |d| d.min(token_deadline)))`. No
   arithmetic can panic.
2. Add private `struct RegistrationRequest<'a> { state: &'a WsAppState,
   path: &'a str, binding: &'a WsPathBinding, connection_key: &'a str, out_tx:
   &'a mpsc::Sender<WsMessage>, deadline: Option<tokio::time::Instant> }`
   (gate/close_tx fields are added in Task 2.5 at first use) and `async fn
   verify_binding_and_register(req: &RegistrationRequest<'_>) ->
   Result<(), &'static str>` (one struct argument keeps clippy
   `too_many_arguments` clean). Acquire `req.state.dispatch.read().await`;
   verify
   `table.get(req.path).is_some_and(|tx| tx.same_channel(&req.binding.env_tx))`
   else `Err("stale binding")`; RE-CHECK expiry UNDER THE GUARD with `if
   req.deadline.is_some_and(|d| d <= tokio::time::Instant::now()) { return
   Err("connection lifetime expired"); }` BEFORE any insert; on success call
   `req.binding.registry.insert(req.connection_key.to_string(),
   req.out_tx.clone())` (existing registry `insert`; Task 2.5 switches this
   call to `insert_connection` with `req.gate` and `req.close_tx`) when the
   registry is Some and return `Ok(())`. No `.await` after acquiring the
   guard. `ConnectionEntry`, `insert_connection`, and `close_connection` are
   introduced together in Task 2.5 where their fields get both writer and
   reader.
4. In `ws_handler`, create `(close_tx, close_rx) = mpsc::channel::<CloseSignal>(1)`
   and `gate = Arc::new(CloseGate::default())` before the writer task; compute
   `let max_lifetime = path_registry.as_ref().map(|r|
   r.max_connection_lifetime()).unwrap_or(Duration::ZERO);` and `let deadline
   = connection_lifetime_deadline(carrier.as_ref(), max_lifetime);` BEFORE the
   binding check/registration. Call `verify_binding_and_register(&RegistrationRequest
   { state: &state, path: &path, binding: &binding, connection_key:
   &connection_key, out_tx: &out_tx, deadline })` (also re-verifying expiry
   under the read guard); on `Err(reason)`: do NOT insert;
   call `gate.close()`; send `CloseSignal { code: 1008, reason:
   reason.into() }` on `close_tx`; drop `out_tx`; await the writer; log
   `info!` with connection key and path only; and return. Keep the existing
   over-limit 1013 behavior; spawn `run_ws_writer(sink, out_rx, close_rx,
   Arc::clone(&gate))`.
5. Add in-crate unit tests:
   `verify_binding_and_register_refuses_expired_deadline_without_insert`
   (manual `WsAppState` + `WsPathBinding` + empty `WsConnectionRegistry`; call
   the helper via `RegistrationRequest` with `deadline = Some(Instant::now())`; assert it returns
   `Err("connection lifetime expired")` AND `registry.len() == 0` (actual
   insertion outcome, no sampling); same call with a future deadline returns
   `Ok(())` and `registry.len() == 1`);
   `registry_lifetime_roundtrip` (set 2500 ms with
   `set_max_connection_lifetime`, assert `max_connection_lifetime()` returns
   2500 ms, default is zero);
   `verify_binding_and_register_refuses_expiry_that_occurs_while_guarded`
   (`#[tokio::test]` current-thread: hold `state.dispatch.write().await`;
   create a oneshot `started` channel and spawn a task that sends `started`
   then awaits `verify_binding_and_register(&RegistrationRequest { state,
   path, binding, connection_key, out_tx, deadline:
   Some(tokio::time::Instant::now() + 500 ms) })`; await `started`
   with `tokio::time::timeout(Duration::from_secs(2), started).await.expect(
   "started timeout")` on the real clock, so the task is parked on the
   dispatch read guard; then `tokio::time::pause()`, advance 600 ms, drop the
   write guard; await the join with
   `tokio::time::timeout(Duration::from_secs(2), handle).await.expect("join
   timeout").expect("task not panicked")`, then assert
   `Err("connection lifetime expired")` and `registry.len() == 0`).
6. Add in-crate unit tests `connection_lifetime_deadline_ignores_non_integer_exp`
   (claims `exp` as string `"soon"`, negative `-5`, float `1.5` each yield
   None with zero lifetime; claims Null yields None),
   `connection_lifetime_deadline_uses_earlier_bound` (configured 1 s beats far
   exp; past exp yields `Some(d)` with `d <= Instant::now()`), and
   `connection_lifetime_deadline_handles_extreme_exp` (`exp = u64::MAX` does
   not panic and yields None).
7. Run `ws_already_expired_admission_not_registered_and_closes_1008`,
   `ws_no_deadline_keeps_connection_open`, and the unit tests.

**Tests:**
- `ws_already_expired_admission_not_registered_and_closes_1008` (Task 1.1).
- In-crate `verify_binding_and_register_refuses_expired_deadline_without_insert`
  and `verify_binding_and_register_refuses_expiry_that_occurs_while_guarded`
  via `cargo test -p camel-component-ws --lib verify_binding_and_register`.
- In-crate `registry_lifetime_roundtrip` via `cargo test -p camel-component-ws --lib registry_lifetime_roundtrip`.
- `connection_lifetime_deadline_ignores_non_integer_exp`, `connection_lifetime_deadline_uses_earlier_bound`, `connection_lifetime_deadline_handles_extreme_exp` via `cargo test -p camel-component-ws --lib connection_lifetime_deadline`.

**Acceptance:**
- `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_already_expired` exits 0.
- `cargo test -p camel-component-ws --lib verify_binding_and_register` exits 0.
- `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_no_deadline` exits 0.
- `cargo test -p camel-component-ws --lib connection_lifetime_deadline` exits 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.

- [ ] 2.4

### Task 2.5: Liveness-aware read loop with lifetime deadlines and pending dispatch

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Restructure the `ws_handler` read loop into one `tokio::select!` state
   machine using `tokio::time::Instant` deadlines (the policy ticker is added
   in Task 2.7, not here; do not add unused constants or placeholder
   functions):
   - `idle_deadline: Option<Instant>` set to `now + path_config.idle_timeout`
     when `idle_timeout > ZERO`, active ONLY while waiting for
     `stream.next()` (baseline behavior: the old idle timer wrapped only
     `stream.next()`). Reset after every received `Some(Ok(_))` message; when
     a Text/Binary frame becomes a pending dispatch, CLEAR/disable the idle
     deadline while the route send is pending (idle timeout must NOT fire
     while dispatch is blocked) and re-arm it to `now + idle_timeout` after
     the send completes before returning to the stream wait.
   - `lifetime_deadline = deadline` computed in Task 2.4; the lifetime
     deadline stays live in ALL phases (stream wait, pending dispatch, and the
     post-loop writer drain below).
   - Pending dispatch: when a Text/Binary frame builds an `ExchangeEnvelope`,
     keep it as a pinned `let mut pending_send = Box::pin(env_tx
     .send(envelope));`; while a pending send exists, DISABLE `stream.next()`
     in the select (inbound backpressure preserved; a second frame cannot
     replace the pending envelope) and select only `&mut pending_send`
     against the earlier of `idle_deadline`/`lifetime_deadline` (helper async
     fn waits until an `Option<Instant>` or `std::future::pending()` when both
     are None). On send `Ok(())` clear the pending send; on send `Err`
     (route channel closed) break the loop (existing exit-on-send-error
     behavior preserved); if a deadline fires while pending, drop the future
     (claim releases) and close the connection.
   - No pending send and no idle/no lifetime: select only `stream.next()`.
2. Change `WsConnectionRegistry.connections` value type to private
   `struct ConnectionEntry { tx: mpsc::Sender<WsMessage>, gate:
   Option<Arc<CloseGate>>, close_tx: Option<mpsc::Sender<CloseSignal>> }`.
   Keep `pub fn insert(key, tx)` storing `gate: None, close_tx: None`;
   `snapshot_senders`/`get_senders_for_keys` clone `entry.tx` and SKIP
   entries whose gate is closed; `len()` counts only entries whose gate is
   not closed; `is_empty()` returns `self.len() == 0` (same logical visibility
   rule); `remove` unchanged. Thus the gate close is the single
   linearization point visible to registry readers and to the writer; the
   physical map removal follows. Add `pub(crate) fn insert_connection(&self, key: String, tx:
   mpsc::Sender<WsMessage>, gate: Arc<CloseGate>, close_tx:
   mpsc::Sender<CloseSignal>)`; extend `RegistrationRequest` (Task 2.4) with
   `gate: &'a Arc<CloseGate>` and `close_tx: &'a mpsc::Sender<CloseSignal>`
   fields (first use), change `verify_binding_and_register` to call
   `insert_connection` with them inside the guard, and update `ws_handler`'s
   call accordingly (fields gain their writers and readers in the same task). Add `pub(crate) fn close_connection(&self, key:
   &str, signal: CloseSignal) -> bool`: clone `Arc<CloseGate>` and
   close sender from the map entry, drop the map guard, call `gate.close()`
   (the linearization point; the returned flag is stored in
   `closed_during_write` and consulted by the writer via
   `was_writing_at_close()`), then `self.connections.remove(key)` (registry
   removal at decision time), then `let _ = close_tx.try_send(signal)`; return
   whether the entry existed. Add in-crate unit test
   `close_connection_removes_key_at_decision_and_gate_blocks_cloned_sender`
   (insert_connection with a gate + clone of the tx; call close_connection
   using its own returned `close_rx` (do not claim to withhold the signal
   `close_connection` sends); assert immediately: returned true, `len()==0`,
   `snapshot_senders()` empty, `gate.is_closed()==true`; enqueue through the
   cloned tx; drive `run_ws_writer` with the gate closed and the signal
   received from `close_rx` and assert no data frame written). The
   gate-withheld-signal case is covered separately by
   `gated_sink_queued_data_not_written_with_close_signal_withheld` in Task
   2.3, which calls `gate.close()` directly.
3. Close handling (commit once; never abort a writer that is committing):
   - Add `#[derive(Clone)]` to `CloseSignal` (Task 2.3) and a private
     synchronous `fn commit_close_once(registry:
     Option<&Arc<WsConnectionRegistry>>, connection_key: &str, gate:
     &CloseGate, close_tx: &mpsc::Sender<CloseSignal>, signal: CloseSignal)
     -> bool`. When `gate.is_closed()` it returns `false` and does nothing
     (a close is committed at most once per connection). Otherwise, when
     `registry` is Some and `registry.close_connection(connection_key,
     signal.clone())` returns true, it returns `true`. Otherwise (no
     registry, or the key was already removed) it calls `gate.close()` and
     `let _ = close_tx.try_send(signal);` and returns `true`. Only the
     connection's own handler task calls it, so the `is_closed` check and
     the close cannot race another commit.
   - Lifetime expiry in the read loop (stream wait or pending dispatch)
     calls `commit_close_once(path_registry.as_ref(), &connection_key,
     &gate, &close_tx, CloseSignal { code: 1008, reason: "connection
     lifetime expired".into() })` WITHOUT taking any dispatch guard (the
     lifetime cutoff does not depend on policy), logs `info!` with the
     connection key and path only, sets `close_committed = true`, and
     breaks. Idle timeout keeps the existing 1000 close through the data
     channel and breaks with `close_committed = false`. The 1009 and 1013
     behavior stays unchanged.
   - Post-loop drain. Keep the existing heartbeat abort and
     `registry.remove(&connection_key)`, then hand `out_tx` and the writer
     to ONE private helper. Never await the writer anywhere else after the
     loop: `enum DrainMode { Committed, Open { lifetime_deadline:
     Option<Instant> }, ProtocolClose { protocol_deadline: Instant,
     lifetime_deadline: Option<Instant> } }` and `async fn
     drain_writer(writer: &mut JoinHandle<()>, out_tx:
     mpsc::Sender<WsMessage>, mode: DrainMode, commit_lifetime_close: impl
     FnOnce()) -> bool`. `ws_handler` selects the mode as follows:
     `close_committed` → `Committed`; else `protocol_close_deadline` is
     Some → `ProtocolClose`; else `Open`. The closure calls
     `commit_close_once(..)` with the lifetime `CloseSignal` above.
     - `Committed`: `drop(out_tx)`, then `shutdown_writer_within(writer,
       Instant::now() + WS_CONTROL_CLOSE_DEADLINE * 2).await`. The closure
       is NOT called (the close is already committed). An idle writer holds
       the signal and sends 1008 within its own `WS_CONTROL_CLOSE_DEADLINE`.
       An in-flight writer abandons its send and returns at once. The
       backstop is twice the writer's own close budget, so the abort never
       pre-empts an idle writer's 1008 attempt. It fires only for a writer
       that does not honour the signal.
     - `Open { lifetime_deadline: None }`: `drop(out_tx)`, then `let _ =
       (&mut *writer).await;` and return true (baseline behavior).
     - `Open { lifetime_deadline: Some(d) }`: `drop(out_tx)`, then
       `tokio::select! { biased; _ = &mut *writer => true, _ =
       tokio::time::sleep_until(d) => { commit_lifetime_close();
       shutdown_writer_within(writer, Instant::now() +
       WS_CONTROL_CLOSE_DEADLINE * 2).await } }`. The deadline commits the
       close (the gate drops queued frames such as a queued 1000) and then
       waits exactly as `Committed`. It never aborts first.
     - `ProtocolClose { protocol_deadline, lifetime_deadline }`:
       `tokio::select! { biased; ok = finish_protocol_close(out_tx, writer,
       protocol_deadline) => ok, _ = wait_until(lifetime_deadline) => {
       commit_lifetime_close(); shutdown_writer_within(writer,
       Instant::now() + WS_CONTROL_CLOSE_DEADLINE * 2).await } }`, where
       `wait_until(None)` is `std::future::pending()`. Both waits inside
       `finish_protocol_close` (enqueueing 1009 under backpressure, and
       draining the writer) race the lifetime deadline. When the protocol
       arm wins, 1009 is delivered exactly as today. When the lifetime
       deadline wins, the gate drops a queued 1009, an in-flight 1009 write
       disconnects, and an idle writer sends 1008. `tokio::select!` drops
       the losing future (and its `&mut writer` borrow) before the handler
       runs.
   Add in-crate unit tests that drive the REAL `run_ws_writer` (Task 2.3)
   over the Task 2.3 `TestSink`, whose `start_send` records every accepted
   item in a shared `Arc<std::sync::Mutex<Vec<WsMessage>>>`. Never use a
   fake writer task or a callback spy. `true` from `drain_writer` means the
   writer exited by itself (`shutdown_writer_within` aborts only when it
   returns false):
   - `drain_writer_committed_close_with_expired_deadline_sends_1008`
     (paused clock; spawn `run_ws_writer` on an idle sink; call
     `commit_close_once(None, "k", &gate, &close_tx, CloseSignal { code:
     1008, reason: "connection lifetime expired".into() })`; call
     `drain_writer(&mut writer, out_tx, DrainMode::Committed, ||
     panic!("must not re-commit"))`; assert it returns true and the sink
     recorded exactly one item, `Close` with code 1008);
   - `drain_writer_lifetime_deadline_during_open_drain_commits_then_sends_1008`
     (an idle writer kept alive by a cloned `out_tx` that the test holds,
     standing in for a producer snapshot sender; `DrainMode::Open {
     lifetime_deadline: Some(now + 100 ms) }` with a closure that calls
     `commit_close_once`; advance 200 ms; assert the helper returned true,
     `gate.is_closed()`, and the sink recorded exactly `Close` 1008; then
     push one message through the clone and assert the sink still holds
     only that close frame);
   - `drain_writer_lifetime_deadline_with_in_flight_write_disconnects`
     (a data send blocked on the sink permit; the same `Open` deadline;
     advance 200 ms; assert the helper returned true and the sink recorded
     no close frame);
   - `drain_writer_returns_normally_before_deadline` (the writer drains a
     queued message and exits before the deadline; the closure is
     `|| panic!("must not commit")` and is never called);
   - `drain_writer_protocol_close_delivers_1009_before_lifetime` (idle
     sink; `ProtocolClose { protocol_deadline: now + 1 s,
     lifetime_deadline: Some(now + 30 s) }`; assert the sink recorded
     `Close` 1009 and the closure (`|| panic!(..)`) was not called);
   - `drain_writer_lifetime_preempts_blocked_protocol_close` (the sink
     blocks `poll_ready` on its permit, so the 1009 write stays in flight;
     `ProtocolClose { protocol_deadline: now + 1 s, lifetime_deadline:
     Some(now + 100 ms) }` with a closure that calls `commit_close_once`;
     advance 200 ms; assert `gate.is_closed()`, the helper returned true
     before `now + 1 s`, and no close frame was recorded (in-flight
     disconnect)).
4. Ensure every await in the loop is inside a `select!` with the deadline arms
   (no bare `stream.next().await` or `env_tx.send(envelope).await` outside the
   state machine). The protocol-too-long path keeps `protocol_close_deadline`
   and `finish_protocol_close` unchanged, and reaches them ONLY through
   `DrainMode::ProtocolClose` (step 3). No separate
   `finish_protocol_close(..).await` remains in `ws_handler`.
5. Run the lifetime tests and the existing ws lib test suite.

**Tests:**
- In-crate `close_connection_removes_key_at_decision_and_gate_blocks_cloned_sender` via `cargo test -p camel-component-ws --lib close_connection_removes_key`.
- In-crate `drain_writer_committed_close_with_expired_deadline_sends_1008`, `drain_writer_lifetime_deadline_during_open_drain_commits_then_sends_1008`, `drain_writer_lifetime_deadline_with_in_flight_write_disconnects`, `drain_writer_returns_normally_before_deadline`, `drain_writer_protocol_close_delivers_1009_before_lifetime`, and `drain_writer_lifetime_preempts_blocked_protocol_close` via `cargo test -p camel-component-ws --lib drain_writer` (real `run_ws_writer` over the Task 2.3 `TestSink`).
- `ws_exp_deadline_closes_1008_and_removes_registry` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_exp_deadline_closes_1008_and_removes_registry`.
- `ws_max_connection_lifetime_closes_1008_before_exp` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_max_connection_lifetime`.
- `ws_exp_deadline_fires_while_route_channel_blocked` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_exp_deadline_fires_while_route_channel_blocked`.
- `ws_exp_deadline_without_registry_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_exp_deadline_without_registry`.
- Existing `cargo test -p camel-component-ws --lib` idle/1009/stop tests.

**Acceptance:**
- The four filters above exit 0; `ws_no_deadline_keeps_connection_open` still exits 0.
- `cargo test -p camel-component-ws --lib close_connection_removes_key` exits 0.
- `cargo test -p camel-component-ws --lib drain_writer` exits 0.
- `cargo test -p camel-component-ws --lib` passes.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.

- [ ] 2.5

### Task 2.6: AuthSnapshot, PolicyFingerprint, registration verification, managed admission

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Add private `AuthSnapshot { provider_ref: String, entry:
   Arc<camel_auth::ProviderEntry>, audiences: BTreeSet<String>, issuers:
   BTreeSet<String> }` with `fn from_context(ctx:
   Option<&camel_component_api::SecurityContext>) -> Option<Self>`: None for
   absent/plan-less/Public plans; for protected plans require
   `plan.provider_ref` Some, `ctx.providers` Some, and
   `providers.resolve(provider_ref)` Some (else None); effective binding =
   `plan.audience_binding.as_ref().or(entry.audience_binding.as_ref())`;
   normalize both `audiences` and `issuers` into `BTreeSet<String>` (empty set
   when binding None); retain `Arc<ProviderEntry>`. Add `fn equivalent(&self,
   other: &Self) -> bool` = `provider_ref == other.provider_ref &&
   Arc::ptr_eq(&self.entry, &other.entry) && audiences == other.audiences &&
   issuers == other.issuers`.
2. Add private `PolicyFingerprint` with `plan_present: bool`, `access:
   Option<FingerprintAccess>` (`Public`, `Authenticated`, `Authorized(Arc<dyn
   SecurityPolicy>)`), `provider_ref: Option<String>`, `credential_sources:
   Vec<camel_api::security_policy::CredentialSource>`, `raw_audience_binding:
   Option<camel_api::security_policy::AudienceBinding>`; `fn from_context(ctx:
   Option<&SecurityContext>) -> Self`; manual `PartialEq` comparing presence,
   access tag, `Arc::ptr_eq` for `Authorized` policy Arc, and equality for the
   rest; manual `Clone` retaining the policy Arc.
3. In `dispatch_handler` snapshot block under the dispatch read guard: clone
   `sec_ctx_opt`; compute `policy_fingerprint` and `auth_snapshot`; detect a
   managed path with absent plan (`sec_ctx_opt.is_none()` and
   `path_registry.as_ref().is_some_and(|r| r.is_policy_managed())`):
   increment `e:ws:authz` on the path route_id, warn without claims, return
   `ws_upgrade_auth_error(&CamelError::Unauthorized("security policy
   missing".into()))` (403). Keep legacy absent pass-through (no managed
   marker). Extend private `WsPathBinding` with `policy_fingerprint:
   PolicyFingerprint` and `auth_snapshot: Option<AuthSnapshot>`.
4. Extend `verify_binding_and_register` (Task 2.4) INSIDE the same dispatch
   read guard, after the binding and deadline checks and BEFORE the insert:
   clone `state.path_policies.get(path)`; compute `current_fp =
   PolicyFingerprint::from_context(current.as_ref())` and `current_snap =
   AuthSnapshot::from_context(current.as_ref())`; require `current_fp ==
   binding.policy_fingerprint` AND if `binding.auth_snapshot` is Some then
   `current_snap.as_ref().is_some_and(|c| binding.auth_snapshot.as_ref()
   .is_some_and(|a| c.equivalent(a)))`, else `current_snap.is_none()`; on
   mismatch return `Err("security policy changed")` BEFORE any insert; on
   match call `insert_connection` and return `Ok(())`. The fingerprint and
   snapshot comparison, expiry re-check, and insertion all happen inside this
   one read-guard critical section. On `Err(reason)` in `ws_handler`:
   `gate.close()`, send `CloseSignal { code: 1008, reason: reason.into() }` on
   `close_tx`, drop `out_tx`, await writer, log and return.
5. Add in-crate unit tests
   `auth_snapshot_normalizes_audience_and_issuer_sets` (order/duplicate
   insensitive; `Some(empty)` vs provider fallback differs when provider
   binding non-empty),
   `auth_snapshot_pointer_identity` (two registries same content → not
   equivalent; clone of same Arc → equivalent), and
   `verify_binding_and_register_refuses_snapshot_mismatch_without_insert`
   (manual `WsAppState` + `WsPathBinding` whose `policy_fingerprint` differs
   from the current `path_policies` context; call the helper → `Err("security
   policy changed")` and `registry.len() == 0`; matching context → `Ok(())`
   and `registry.len() == 1`);
   `finish_start_publishes_plan_before_dispatch_entry_and_stop_removes_dispatch_before_plan`
   (isolated `WsAppState` + two real `WsConsumer` instances A and B with
   DISTINCT binding identities: different `max_connections` markers 7 vs 11,
   distinct `SecurityContext`/provider registries, and distinct registry Arcs
   visible in-crate as `consumer.registry`. Spawn a reader task that loops
   acquiring `state.dispatch.read().await`, snapshots the dispatch sender
   presence plus config marker, registry Arc pointer, and policy presence, and
   sends each observation over an unbounded channel. Start with A published;
   assert reader observes marker 7 + A registry Arc + policy. Barrier: await
   from the reader channel an observation with marker 11 + B registry Arc +
   B policy after starting B (proves the transition was actually observed,
   not just polled); assert no observation ever pairs a dispatch entry with a
   missing plan/registry or mismatched marker/registry/policy. Then stop B
   via the teardown path and await from the reader channel an ABSENT
   observation; assert no observation after stop ever shows the B dispatch
   entry paired with a removed plan. This owns the "start publishes plan
   before dispatch entry" and "stop removes dispatch entry before plan"
   scenarios — `ws_upgrade_authorization_test.rs` covers only the stale
   upgrade scenario);
   `binding_snapshot_never_observes_mixed_binding` (same reader-task +
   observation-channel mechanism across two alternating bindings A and B
   with distinct markers (7 vs 11), distinct registry Arcs, and distinct
   policies/provider registries; the reader captures a CLONE of the dispatch
   sender plus config marker, registry Arc pointer, and policy fingerprint.
   Retain the expected sender clones `sender_a`/`sender_b` (read from the
   dispatch table after each start) and expected `PolicyFingerprint`s. Assert
   every observation pairs `sender.same_channel(&sender_a)` with marker 7 +
   registry A Arc + policy fingerprint A, OR `same_channel(&sender_b)` with
   marker 11 + registry B Arc + policy fingerprint B, OR absent — never an
   old sender paired with new state, nor any marker/registry/policy mix.
   Require explicit channel barriers for at least one A, one B, and one
   absent observation).
6. Update the Task 1.3 tests to use the new helper forms as noted in Task 2.2
   (`swap_policy` uses `publish_path_policy`, unbound false check) and run
   them.

**Tests:**
- `ws_managed_path_missing_plan_rejects_new_admission` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_managed_path_missing_plan`.
- `ws_legacy_path_publication_marks_managed` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_legacy_path_publication`.
- `ws_policy_admission_snapshot_mismatch_refuses_registration` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_admission_snapshot_mismatch`.
- `ws_provider_change_during_auth_refuses_registration` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_provider_change_during_auth`.
- In-crate `cargo test -p camel-component-ws --lib auth_snapshot` and `cargo test -p camel-component-ws --lib verify_binding_and_register_refuses_snapshot_mismatch`.
- `cargo test -p camel-component-ws --test ws_upgrade_authorization_test` (existing stale-upgrade scenario).
- `cargo test -p camel-component-ws --lib finish_start_publishes_plan_before_dispatch_entry` and `cargo test -p camel-component-ws --lib binding_snapshot_never_observes_mixed_binding` (start/stop/mixed-binding scenarios).
- `cargo test -p camel-test --test ws_security_test` (external literal constructors compile and pass).

**Acceptance:**
- The four integration filters, `--lib auth_snapshot`, `--lib verify_binding_and_register_refuses_snapshot_mismatch`, `--lib finish_start_publishes_plan_before_dispatch_entry`, `--lib binding_snapshot_never_observes_mixed_binding`, `ws_upgrade_authorization_test`, and `camel-test --test ws_security_test` exit 0.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.

- [ ] 2.6

### Task 2.7: Policy recheck tick, revocation helper and single-plan evaluation

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Add private `WS_POLICY_EVAL_TIMEOUT: Duration = Duration::from_secs(2)`
   and `const WS_POLICY_RECHECK_INTERVAL: Duration = Duration::from_secs(1)`
   (first use). Wire the read-loop policy arm: `tokio::time::interval(
   WS_POLICY_RECHECK_INTERVAL)` with `MissedTickBehavior::Delay`, consume the
   immediate first tick once before the loop, and select `policy_ticker.tick()`
   against `stream.next()`, any pending dispatch send, and the idle/lifetime
   deadlines. Add private `fn admission_exchange(path: &str, remote_addr:
   &str, carrier: &AuthenticatedPrincipal) -> Exchange` (empty body, headers
   `CamelWsPath` / `CamelWsRemoteAddress`, `camel_auth::install_carrier`) and
   use it in `dispatch_handler`'s `Authorized` admission branch and in
   re-evaluation.
2. Implement `enum PolicyTickAction { Continue, Close { reason: &'static str } }`
   and the private async `handle_policy_tick` seam invoked from the read-loop
   policy arm, with a private per-connection `PolicyWatch` state holding
   `admitted_snapshot: Option<AuthSnapshot>`, `last_observed_fp:
   PolicyFingerprint`, `episode: Option<Instant>` (None until an evaluation
   starts; set once per episode and never reset by later replacements), and
   `evaluating_fp: Option<PolicyFingerprint>` (the snapshot whose evaluation
   is in flight). Initialise it from the admission binding:
   `admitted_snapshot = binding.auth_snapshot.clone()`, `last_observed_fp =
   binding.policy_fingerprint.clone()`, `episode = None`, `evaluating_fp =
   None`. There are two close classes with DIFFERENT commit rules:
   - **Lifetime close** (does not depend on policy): committed with
     `commit_close_once` (Task 2.5) WITHOUT any dispatch guard; it never
     waits to acquire one.
   - **Policy close** (provider changed, revoked, evaluation timed out):
     committed with `commit_close` WHILE the dispatch read guard used for
     the judgement is held, so a granting publication cannot land between
     validation and cutoff.
   Checkpoint machinery:
   - Add a private helper `async fn read_dispatch_before(dispatch:
     &tokio::sync::RwLock<HashMap<String, mpsc::Sender<ExchangeEnvelope>>>,
     lifetime_deadline: Option<Instant>) ->
     Option<tokio::sync::RwLockReadGuard<'_, HashMap<String,
     mpsc::Sender<ExchangeEnvelope>>>>`. With `Some(d)` it acquires inside
     `tokio::select! { biased; _ = tokio::time::sleep_until(d) => None, g =
     dispatch.read() => Some(g) }` and, when it acquires a guard at or after
     `d`, drops the guard and returns None. With `None` it returns
     `Some(dispatch.read().await)`. `None` means ONLY "lifetime expired":
     the caller commits the lifetime close without a guard and returns
     `PolicyTickAction::Close { reason: "connection lifetime expired" }`.
     The episode deadline NEVER bounds guard acquisition; `judge_policy`
     decides it inside the guard (rule 4). Use this helper for EVERY
     dispatch read in ticks, completions, and the episode timer (never a
     bare `dispatch.read().await` there). Bound without a lifetime: every
     holder of the dispatch guard (`finish_start`, `stop`,
     `publish_path_policy`, the `dispatch_handler` snapshot,
     `verify_binding_and_register`, and the checkpoints here) holds it only
     in a synchronous section with no `.await` while it is live, so the
     acquisition waits only for synchronous critical sections; Task 2.8
     Acceptance pins this invariant.
   - Add ONE private SYNCHRONOUS judgement used by every policy checkpoint
     (tick, evaluation completion, episode timer): `fn judge_policy(table:
     &HashMap<String, mpsc::Sender<ExchangeEnvelope>>, ctl:
     &PolicyTickContext<'_>, watch: &mut PolicyWatch, now: Instant,
     completion: Option<&PolicyOutcome>) -> PolicyJudgement`, with
     `struct PolicyOutcome { evaluated_fp: PolicyFingerprint, granted: bool }`
     (`granted` is true only when `enforce_dispatch` returns `Ok` and, for
     `Authorized`, the policy returns `Ok(AuthorizationDecision::Granted {
     .. })`; every other decision and every `Err` is false) and `enum
     PolicyJudgement { Keep, Close { reason: &'static str }, Evaluate { ctx:
     SecurityContext, fp: PolicyFingerprint } }`. It computes
     `binding_current = table.get(ctl.path).is_some_and(|tx|
     tx.same_channel(&ctl.binding.env_tx))`, clones the current context from
     `ctl.state.path_policies`, computes `current_fp =
     PolicyFingerprint::from_context(current.as_ref())`, and applies these
     rules in order (the first match wins):
     1. `!binding_current` → clear `episode` and `evaluating_fp`; `Keep` (a
        replacement or removal binding owns teardown; never revoke under
        another binding's policy).
     2. Current entry absent, plan absent, or `Public` plan → set
        `last_observed_fp = current_fp`, clear `episode` and
        `evaluating_fp`; `Keep` (never revoke from a missing snapshot; the
        admitted snapshot stays unchanged).
     3. Protected plan and (`watch.admitted_snapshot` is None, or
        `AuthSnapshot::from_context(current.as_ref())` is None, or the two
        are not `equivalent`) → `Close { reason: "provider changed" }`. This
        rule runs on EVERY call, whether or not the fingerprint changed.
     4. `watch.episode.is_some_and(|d| now >= d)` → `Close { reason:
        "authorization evaluation timed out" }` (a ready grant at or after
        the episode deadline never wins).
     5. `completion` is Some and `completion.evaluated_fp == current_fp` →
        if `granted`: set `last_observed_fp = current_fp`, clear `episode`
        and `evaluating_fp`, `Keep`; otherwise `Close { reason:
        "authorization revoked" }`.
     6. `completion` is Some (a stale result: its fingerprint differs) →
        discard it and `Evaluate` the current snapshot at once (do not wait
        for the next tick).
     7. `evaluating_fp` is Some and differs from `current_fp` → `Evaluate`
        (supersession; the caller drops the in-flight evaluation). Equal →
        `Keep` (let it run).
     8. No evaluation in flight and `current_fp != last_observed_fp` →
        `Evaluate`; otherwise `Keep`.
     On `Evaluate`, set `episode = Some(now + WS_POLICY_EVAL_TIMEOUT)` only
     when it is None, and set `evaluating_fp = Some(fp.clone())`.
   - Checkpoint procedure (the same for tick, completion, and episode
     timer): `let Some(table) = read_dispatch_before(&ctl.state.dispatch,
     lifetime_deadline).await else { /* lifetime close via
     commit_close_once, no guard */ return Close };` then `let judgement =
     judge_policy(&table, ctl, watch, Instant::now(), completion);`. On
     `Close`, call `commit_close(ctl, reason)` while `table` is still alive,
     then `drop(table)`, then `telemetry_after_close`. On `Keep` or
     `Evaluate`, `drop(table)`. There is no `.await` while `table` is
     alive.
   - Evaluation (this task runs it inline in the tick arm; Task 2.8 makes
     it non-blocking): from `Evaluate.ctx`, build the admission Exchange
     with the stored carrier, run `enforce_dispatch(&plan, &exchange)` and,
     for `Authorized`, `policy.evaluate(&mut exchange, &AuthContext {
     principal: &carrier, transport: TransportId::Ws })`, all under
     `tokio::time::timeout_at(episode_deadline, eval_future)`. On
     completion, run the checkpoint with `Some(&PolicyOutcome {
     evaluated_fp: fp, granted })`. On elapse, run it with `None` (rule 4
     then closes unless rules 1-3 apply). A further `Evaluate` loops inline
     under the same episode deadline (rule 4 bounds the loop).
3. Add private `struct PolicyTickContext<'a> { connection_key: &'a str, path:
   &'a str, route_id: &'a str, state: &'a WsAppState, binding: &'a
   WsPathBinding, path_registry: Option<&'a Arc<WsConnectionRegistry>>, gate:
   &'a Arc<CloseGate>, close_tx: &'a mpsc::Sender<CloseSignal> }` (one struct
   argument avoids clippy `too_many_arguments`) and two private helpers:
   - synchronous `fn commit_close(ctl: &PolicyTickContext<'_>) -> bool` =
     `commit_close_once(ctl.path_registry, ctl.connection_key, ctl.gate,
     ctl.close_tx, CloseSignal { code: 1008, reason: "authorization
     revoked".into() })`, called ONLY while the dispatch read guard of the
     judgement is held (policy closes);
   - `fn telemetry_after_close(ctl: &PolicyTickContext<'_>, reason: &str)`,
     which increments `ctl.state.runtime.metrics().increment_errors(ctl.route_id,
     "e:ws:authz")` and emits `tracing::warn!(connection_key =
     %connection_key, path = %path, reason = %reason, "WS connection closed:
     security policy no longer admits connection")` (no subject, claims, or
     remote address). It is called after the guard is dropped, and only
     when `commit_close` returned true.
   The lifetime close never uses `commit_close` or `telemetry_after_close`:
   it uses `commit_close_once` with the lifetime `CloseSignal` and the Task
   2.5 `info!` log. EVERY `PolicyTickAction::Close` returned by
   `handle_policy_tick` has already been committed exactly once (policy
   closes under the guard, lifetime closes without it). On
   `PolicyTickAction::Close`, the read loop sets `close_committed = true`,
   breaks, and drains with `DrainMode::Committed` (Task 2.5); it never calls
   a commit function itself.
   Add in-crate unit tests for `judge_policy` (manual `WsAppState` +
   `WsPathBinding`, a `PolicyWatch` with an admitted protected snapshot):
   `judge_policy_public_before_episode_expiry_keeps_and_clears_episode`
   (episode deadline in the past, current plan `Public` → `Keep`, `episode`
   and `evaluating_fp` None, `last_observed_fp` updated);
   `judge_policy_replaced_binding_keeps_and_clears_episode` (the dispatch
   entry is a different sender, episode expired → `Keep`, episode cleared);
   `judge_policy_ready_grant_at_episode_deadline_closes` (`now` equal to
   the episode deadline, matching completion with `granted: true` →
   `Close { reason: "authorization evaluation timed out" }`);
   `judge_policy_stale_completion_restarts_within_same_episode` (completion
   fingerprint differs from the current protected plan → `Evaluate`,
   `episode` unchanged); and
   `judge_policy_provider_change_closes_with_unchanged_fingerprint`
   (identical fingerprint, provider entry replaced with `register` →
   `Close { reason: "provider changed" }`).
4. Run the policy tests that do not require supersession.

**Tests:**
- `ws_policy_swap_to_stricter_role_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_swap_to_stricter`.
- `ws_policy_swap_public_to_protected_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_swap_public_to_protected`.
- `ws_policy_binding_change_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_binding_change`.
- `ws_effective_audience_binding_tightening_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_effective_audience`.
- `ws_provider_only_change_identical_plan_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_provider_only_change`.
- `ws_equivalent_policy_swap_keeps_connection_open`, `ws_absent_policy_entry_does_not_close`, `ws_protected_absent_protected_keeps_connection_open`, `ws_per_frame_denial_keeps_socket_open` via their filters.
- `ws_policy_revocation_records_metric_and_warn` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_revocation_records_metric_and_warn`.
- `ws_policy_eval_timeout_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_eval_timeout`.
- In-crate `judge_policy_*` unit tests (step 3) via `cargo test -p camel-component-ws --lib judge_policy`.

**Acceptance:**
- All filters listed above exit 0 (Task 1.4 supersession tests may remain red until Task 2.8).
- `cargo test -p camel-component-ws --lib` passes.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.

- [ ] 2.7

### Task 2.8: Evaluation supersession, shared episode budget and precedence

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified)

**Steps:**
1. Make the policy evaluation NON-BLOCKING inside the read loop: hold a
   pinned evaluation future (`Option<Pin<Box<dyn Future<Output =
   PolicyOutcome> + Send>>>`) in the loop state; its fingerprint is
   `watch.evaluating_fp` and its deadline is the shared `watch.episode`
   (Task 2.7). The `tokio::select!` is `biased` and polls, in this order:
   the lifetime deadline, the episode timer (`sleep_until(episode)` only
   while `watch.episode` is Some), the evaluation completion (only while a
   future is held), the policy tick, idle, the pending dispatch send, and
   `stream.next()` (disabled while a dispatch send is pending, preserving
   inbound backpressure). The evaluation future is NOT wrapped in
   `timeout_at`; the episode timer arm owns expiry.
   - Lifetime arm: drop the evaluation future, commit the lifetime close
     with `commit_close_once` (Task 2.5; NO dispatch guard), set
     `close_committed = true`, break. Because this arm is first in a
     `biased` select, a due lifetime always wins over a ready evaluation.
   - The episode-timer, completion, and tick arms all run the Task 2.7
     checkpoint procedure (`read_dispatch_before` bounded by the lifetime
     deadline only, then `judge_policy` under the guard) with `completion`
     = `None`, `Some(&outcome)`, and `None` respectively. The episode timer
     does NOT close unconditionally: `judge_policy` rules 1-2 keep the
     socket and clear the episode when the binding was replaced or the
     current plan is absent/plan-less/`Public` (a `Public` publication that
     lands just before expiry keeps the socket), rule 3 closes on a
     provider change, and rule 4 closes on expiry.
   - Judgement handling: `Close` → drop the evaluation future, run
     `telemetry_after_close` after the guard is dropped, set
     `close_committed = true`, break; `Evaluate { ctx, fp }` → drop any
     in-flight evaluation future and replace it with a new one for `ctx`
     (same `episode`); `Keep` → drop the evaluation future when
     `judge_policy` cleared `evaluating_fp` (rules 1, 2, 5), otherwise keep
     it running.
   - `read_dispatch_before` returning None in any arm → drop the evaluation
     future, commit the lifetime close (no guard), set
     `close_committed = true`, break.
2. Supersession and episode sharing follow from `judge_policy`: rule 7
   aborts a superseded evaluation and starts the latest snapshot under the
   same `episode` (repeated replacements never extend it); rule 6 restarts
   a stale completion at once, without waiting for a tick; rule 4 bounds
   every restart by the shared deadline. A plan reverted to a previously
   granting plan (fingerprint equal to `last_observed_fp`) is evaluated
   again (rule 7), never shortcut.
3. Boundedness: with a configured lifetime, `read_dispatch_before` races
   it, so a contended lock never postpones the lifetime cutoff; with no
   lifetime, guard acquisition is bounded by the no-`.await`-under-guard
   invariant (Task 2.7 step 2, pinned in Acceptance below). In both cases
   the episode deadline is decided inside the guard (rule 4), never by
   refusing to acquire it.
4. Ensure every await (evaluation, tick, pending dispatch, deadline-bounded
   lock acquisition) is inside the state machine so lifetime/idle/episode
   deadlines stay live; drop the evaluation future when closing. Never hold
   the dispatch read guard across an `.await`; release it before telemetry or
   waiting for the writer.
5. Run the entire new test file and existing suites.

**Tests:**
- `ws_policy_swap_during_pending_eval_uses_latest_plan` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_swap_during_pending_eval`.
- `ws_policy_stale_grant_completing_before_superseding_tick_discarded` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_stale_grant_completing`.
- `ws_provider_change_while_eval_pending_closes_1008` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_provider_change_while_eval_pending`.
- `ws_policy_episode_budget_not_extended_by_repeated_supersession` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_episode_budget_not_extended`.
- `ws_policy_revert_to_previously_granting_plan_reevaluates` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_policy_revert_to_previously_granting_plan`.
- `ws_absent_plan_during_pending_eval_keeps_socket_open` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_absent_plan_during_pending_eval`.
- `ws_lifetime_deadline_fires_during_pending_policy_eval` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_lifetime_deadline_fires_during_pending_policy_eval`.
- `ws_public_plan_published_just_before_episode_expiry_keeps_socket_open` via `cargo test -p camel-component-ws --test ws_connection_lifetime_test ws_public_plan_published_just_before_episode_expiry`.
- Full file: `cargo test -p camel-component-ws --test ws_connection_lifetime_test`.
- `cargo test -p camel-component-ws` (entire crate tests).

**Acceptance:**
- `cargo test -p camel-component-ws --test ws_connection_lifetime_test` passes entirely.
- `cargo test -p camel-component-ws` passes entirely.
- `cargo fmt --check --all` exits 0; `cargo clippy -p camel-component-ws --all-targets -- -D warnings` exits 0.
- `judge_policy`, `commit_close`, and `commit_close_once` are synchronous:
  `rg -n 'async fn (judge_policy|commit_close|commit_close_once)\b' crates/components/camel-ws/src/lib.rs`
  prints nothing.
- No dispatch guard is held across an `.await`: the task report lists every
  `read_dispatch_before(` call site and every `dispatch.read()` /
  `dispatch.write()` site in `crates/components/camel-ws/src/lib.rs` (non-test
  code) with the line where its guard is dropped, and there is no `.await`
  between acquisition and drop (checked again by the Task 4.2 holistic review).
- `rg -n 'finish_protocol_close\(' crates/components/camel-ws/src/lib.rs`
  shows non-test calls only inside `drain_writer`.

- [ ] 2.8

## Documentation

### Task 3.1: STE docs — CONTEXT, README and auth docs

**Files:**
- `crates/components/camel-ws/CONTEXT.md` (modified)
- `crates/components/camel-ws/README.md` (modified)
- `docs/src/services/auth.md` (modified)

**Steps:**
1. In ALL THREE documents write STE prose covering: the connection lifetime
   bound (`exp` integer Unix seconds + `maxConnectionLifetimeMs` /
   `max_connection_lifetime_ms`, 1008 only for an idle writable sink within
   1 s, disconnect for in-flight/blocked sink, registry removal at decision);
   in-place policy-change and provider-change closure
   (`WsAppState::publish_path_policy`, dispatch write guard, 1 s tick,
   authentication snapshot with retained `ProviderEntry` identity and
   effective audience binding, 2 s shared evaluation episode, stale grants
   discarded); the managed marker (first publication marks managed; managed
   absent plan refuses new admission with 403; legacy path stays Public
   pass-through; stop removes); the accepted per-frame denial residual (socket
   stays open); and fail-closed on an equal-content provider rebuild (a
   different entry instance closes protected sockets). Note the gRPC residual
   is tracked by `rc-d6rt5` (no code change) only where relevant. Do not edit
   ADRs.
2. In `camel-ws/CONTEXT.md` update the `dispatch_handler` / lifecycle /
   log-level sections accordingly; keep the existing structure and glossary
   terms.
3. In `camel-ws/README.md` update the URI/TOML parameter description (Task 2.1
   added the table row; add the behavior prose and `max_connection_lifetime_ms
   = 0` in the Camel.toml example) and add the policy/lifetime/residual notes.
4. In `docs/src/services/auth.md` update the ws paragraph with the lifetime
   bound, policy/provider change closure, managed marker, accepted per-frame
   residual and equal-content provider rebuild behavior.
5. Run `cargo xtask lint-doc-links` and `cargo xtask lint-context-citations`.

**Acceptance:**
- `cargo xtask lint-doc-links` exits 0; `cargo xtask lint-context-citations` exits 0.
- Each of the three files contains the terms `1008`, `publish_path_policy`
  (or `publish_path_policy` public helper name), `managed`, `per-frame`, and
  equal-content provider rebuild wording (`rg -n` evidence recorded).
- No file under `docs/adr/` is modified (`git diff --stat` shows none).

- [ ] 3.1

## Final verification

### Task 4.1: Final gates and strict validation (ruling §4)

**Files:**
- no source changes; command evidence only

**Steps:**
1. Run from the worktree `/home/shared/rust-camel-worktrees/ws-connection-lifetime`
   with `CARGO_TARGET_DIR=/home/shared/tmp/ws-connection-lifetime/target` and
   `nix develop -c` when `$IN_NIX_SHELL` is unset:
   - `openspec validate ws-connection-lifetime --type change --strict --json`
   - `cargo fmt --check --all`
   - `cargo clippy -p camel-component-ws --all-targets -- -D warnings`
   - `cargo test -p camel-component-ws`
   - `cargo test -p camel-test --test ws_security_test`
   - `cargo xtask lint-unwrap`
   - `cargo xtask lint-test-sleep`
   - `cargo xtask lint-unbounded-wait`
   - `cargo xtask lint-no-free-port`
   - `cargo xtask lint-log-levels`
   - `cargo xtask lint-log-redaction`
   - `cargo xtask lint-metric-labels`
   - `cargo xtask lint-missing-docs-ratchet`
   - `bash scripts/gates-local.sh`
2. Record every exit code in the task report; any non-zero exit sends the
   work back to the owning task.

**Tests:** none new; every gate command above must exit 0.

**Acceptance:**
- Every mandated command in step 1 exits 0; no N/A exemption is accepted for
  any listed gate.
- `openspec validate ws-connection-lifetime --type change --strict --json` reports `valid: true` with 0 issues.

- [ ] 4.1

### Task 4.2: Holistic `r_gpt` review, findings resolution and local commit

**Files:**
- no source changes unless review findings require them

**Steps:**
1. Stage the complete scoped implementation (`git add` the touched paths and
   the change dir) so untracked files are included. Dispatch the holistic
   `@reviewers/r_gpt` review on the COMPLETE staged diff against the merge
   base (`git diff --cached "$(git merge-base HEAD main)"` plus the staged
   change artifacts / `git diff --cached --stat`) — do NOT use a
   `merge-base..HEAD` range because the implementation commit is created only
   after review. Resolve every critical/important finding (re-stage after
   fixes) and re-review until the verdict is APPROVE (absurd minors only may
   be discarded).
2. Write `.review.json` inside `openspec/changes/ws-connection-lifetime/` with
   verdict, reviewer, and an impl hash computed from the staged diff
   (`git diff --cached` content), then stage it.
3. Re-run the Task 4.1 gate commands if any code changed during review.
4. Create ONE local commit (do NOT push, merge, archive, or close bd) of the
   staged tree: `git commit -m "feat(ws): bound connection lifetime and policy
   swaps" -m "Bd: rc-6rhvr"` with optional body giving only the why (token
   `exp` was ignored after upgrade; plan/provider swaps left sockets
   push-eligible). Leave `git status` clean.
5. Park the mission at the merge gate with the gate table, blessing hashes,
   review verdict and disk evidence.

**Acceptance:**
- Holistic review verdict is APPROVE with all critical/important findings resolved.
- `.review.json` exists in the change directory and is committed.
- Local commit exists with subject `feat(ws): bound connection lifetime and policy swaps` and trailer `Bd: rc-6rhvr`; no push/merge/archive/bd close performed.
- `git status --short` is empty.

- [ ] 4.2
