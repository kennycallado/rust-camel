# Tasks: wasm-gate-and-deadline

<!-- Single-phase change. Spec requirements covered:
  R1 = "WASM host call gate MUST cover every wrapper layer" (4 scenarios)
  R2 = "WASM guest invocation MUST be bounded by timeout_secs on every path" (3 scenarios)
-->

## camel-component-api

### Task 1: Move the wrapper-URI grammar to `camel-component-api` and re-import it in `camel-core`

**Files:**
- `crates/components/camel-component-api/src/wrapper_uri.rs` (new)
- `crates/components/camel-component-api/src/lib.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_security.rs` (modified)

**Steps:**
1. Create `wrapper_uri.rs` with module docs stating it is the ONE wrapper grammar (`master:<lock>:<delegate>`, mirrors `MasterUriConfig::parse`) shared by `camel-core` route classification and the wasm host call gate, and that a wrapper must have a non-empty lock and delegate (`splitn(3, ':')`, scheme comparison lowercase `"master"`). Define:
   - `pub const WRAPPER_SCHEMES: [&str; 1] = ["master"];`
   - `pub const MAX_WRAPPER_DEPTH: usize = 8;`
   - `pub fn is_wrapper_scheme(scheme: &str) -> bool { WRAPPER_SCHEMES.contains(&scheme) }`
   - `pub fn unwrap_delegate_uri(uri: &str) -> Option<&str>` — moved verbatim from `route_security.rs` (lines 98-111: `splitn(3, ':')`, `!is_wrapper_scheme(scheme)` → `None`, empty `wrapper_arg` or `delegate` → `None`, else `Some(delegate)`).
   - `pub fn effective_consumer_uri(uri: &str) -> &str` — moved verbatim (`for _ in 0..MAX_WRAPPER_DEPTH` loop calling `unwrap_delegate_uri`).
2. Add `#[cfg(test)] mod tests` in `wrapper_uri.rs` with the tests listed under **Tests** below.
3. Add `pub mod wrapper_uri;` to `crates/components/camel-component-api/src/lib.rs` (no root re-export needed; do not add any dependency to that crate).
4. In `route_security.rs`: delete the local `WRAPPER_SCHEMES`, `MAX_WRAPPER_DEPTH`, `unwrap_delegate_uri` and `effective_consumer_uri` definitions and replace them with
   `pub(crate) use camel_component_api::wrapper_uri::{effective_consumer_uri, unwrap_delegate_uri};`
   plus `#[cfg(test)] pub(crate) use camel_component_api::wrapper_uri::MAX_WRAPPER_DEPTH;` (production code only uses the two functions; `MAX_WRAPPER_DEPTH` is referenced by tests and doc links — an unconditional import would trip `unused_imports` under `-D warnings`). Update the production doc links that reference `[`MAX_WRAPPER_DEPTH`]` (lines ~115 and ~251) to the fully-qualified `[`camel_component_api::wrapper_uri::MAX_WRAPPER_DEPTH`]`. Keep `NESTED_WRAPPER_REJECTION`, `WRAPPED_NON_SERVER_SECURITY_REJECTION`, `MALFORMED_WRAPPER_REJECTION` and `compile_route_security_plan` logic unchanged (same behavior; same error messages; tests reach the re-exported names via the module's existing `use super::*`).
5. Confirm `rg -n "fn unwrap_delegate_uri|fn effective_consumer_uri" crates/camel-core crates/components/camel-component-api` finds exactly one definition of each (in `wrapper_uri.rs`).

**Tests:**
- `unwrap_delegate_splits_wrapper`: setup none → `unwrap_delegate_uri("master:l:file:/x")` → `Some("file:/x")`; `unwrap_delegate_uri("master:a:http://h/x?q=1")` → `Some("http://h/x?q=1")`; `unwrap_delegate_uri("file:/x")` → `None`; `unwrap_delegate_uri("master:lock")` → `None`; `unwrap_delegate_uri("master::file:/x")` → `None`; `unwrap_delegate_uri("master:l:")` → `None`; `unwrap_delegate_uri("Master:l:file:/x")` → `None`. command: `cargo test -p camel-component-api --lib wrapper_uri`. expected: pass after implementation (fail before: no module).
- `effective_consumer_uri_unwraps_to_terminal`: `effective_consumer_uri("master:a:master:a:master:a:seda:jobs") == "seda:jobs"`; a chain of `MAX_WRAPPER_DEPTH + 2` wrappers over `http://h/x` stays wrapped (result `!= "http://h/x"`, `unwrap_delegate_uri(result).is_some()`); exactly `MAX_WRAPPER_DEPTH` wrappers unwrap to `http://h/x`. command: same. expected: pass.
- Core regression suites (existing): `cargo test -p camel-core --lib route_security` and `cargo test -p camel-core --lib wrapped_tests` stay green after the move.

**Acceptance:**
- `cargo test -p camel-component-api --lib` passes, including the two new `wrapper_uri` tests.
- `cargo test -p camel-core --lib --features test-support` passes (route_security, wrapped_tests, boundary suite unaffected).
- `cargo xtask lint-component-deps` exits 0 (no `camel_core::` in components).
- `cargo xtask lint-single-source` exits 0.
- `cargo clippy -p camel-component-api -p camel-core --all-targets -- -D warnings` exits 0.

- [x] 1

## camel-component-wasm — wrapper-aware call gate (R1)

### Task 2: `check_call_capability` + wire both host entry points + prove denial precedes registry lookup

**Files:**
- `crates/components/camel-component-wasm/src/capabilities.rs` (modified)
- `crates/components/camel-component-wasm/src/host_functions.rs` (modified)

**Steps:**
1. Write the tests first (red): add the helper tests to `capabilities.rs` `#[cfg(test)] mod tests` and the two entry-point wiring tests to `host_functions.rs` `#[cfg(test)] mod tests`. Run them and confirm they fail before the implementation exists.
2. In `capabilities.rs` add:
   ```rust
   pub(crate) fn check_call_capability(
       caps: &WasmCapabilities,
       uri: &str,
   ) -> Result<(), crate::bindings::camel::plugin::types::WasmError>
   ```
   Behavior, in order (all new error messages are fixed strings with NO URI/delegate text: `redact_url_fail_closed` preserves a malformed scheme verbatim, so redaction is not enough):
   a. `let outer = uri.split(':').next().unwrap_or("");` if `outer.is_empty()` → `Err(ProcessorError("invalid URI (no scheme)".to_string()))`.
   b. If `camel_component_api::wrapper_uri::is_wrapper_scheme(outer)`:
      - `let delegate = camel_component_api::wrapper_uri::unwrap_delegate_uri(uri).ok_or_else(|| ProcessorError("camel call denied: malformed wrapper URI (expected master:<lock>:<delegate>)".to_string()))?;`
      - Validate the delegate scheme with a local `fn valid_scheme(s: &str) -> bool` matching `camel-endpoint/src/uri.rs::parse_uri`: the delegate must contain `':'`, the part before it must be non-empty and every char `is_ascii_alphanumeric() || c == '-'`; otherwise `Err(ProcessorError("camel call denied: malformed wrapper delegate URI: missing or invalid scheme".to_string()))`.
      - If `is_wrapper_scheme(delegate_scheme)`: return `Err(ProcessorError("camel call denied: nested wrapper chains are not supported".to_string()))` when `unwrap_delegate_uri(delegate).is_some()`, else the malformed-wrapper error above.
      - Collect layers `[outer, delegate_scheme]`; require `caps.can_call(layer)` for each; on failure `Err(ProcessorError(format!("camel call denied: scheme '{layer}' not in capability allowlist")))` (scheme only; no URI text).
   c. Otherwise (plain URI): require `caps.can_call(outer)` → same denied error on failure; `Ok(())`.
3. In `host_functions.rs`:
   - Replace the inline scheme check in `camel_call_impl` (lines ~448-460) with `crate::capabilities::check_call_capability(&caps, &uri)?;` where `let caps = store.with(|mut view| view.get().capabilities.clone());`. Keep the existing `call_depth` recursion guard and `run_async_call` unchanged (its own outer-scheme lookup stays).
   - Replace the inline scheme check in `camel_poll_impl` (lines ~488-500) the same way; keep `run_async_poll`'s own scheme lookup and the recursion guard.
   - In the test-only `camel_call_gate` helper, call `check_call_capability(&self.capabilities, &uri)?` instead of the inline scheme check, then keep the recursion check. (Existing gate test `test_camel_call_denied_without_capability` asserts the error Debug contains "denied" — still true.)

**Tests** (red first; commands `cargo test -p camel-component-wasm --lib capabilities::tests` and `cargo test -p camel-component-wasm --lib host_functions::tests`):
- `outer_only_denies_wrapped_file`: caps `WasmCapabilities::from_scheme_list("master")`; action `check_call_capability(&caps, "master:l:file:/x")`; assert `Err(e)` where `format!("{e:?}")` contains `"file"` and `"denied"`.
- `both_granted_allows_wrapped_file`: caps `"master,file"`; action same URI; assert `Ok(())`.
- `nested_wrapper_chain_denied`: caps `"master,log"`; action `check_call_capability(&caps, "master:a:master:b:log:x")`; assert `Err` whose debug contains `"nested"`.
- `malformed_wrapper_denied`: caps `"master"`; for each of `"master:lock"`, `"master::file:/x"`, `"master:l:"`, `"master:l:noscheme"`, `"master:l:bad_scheme:/x"` assert `Err` whose debug contains `"malformed"`; for the `bad_scheme` input also assert `format!("{e:?}")` does NOT contain `"bad_scheme"` (fixed URI-free message).
- `plain_uri_allowed_and_denied`: caps `"log"`: `"log:info"` → `Ok(())`; `"file:/x"` → `Err` naming `"file"`; `""` → `Err` naming `"invalid URI"`.
- `camel_call_denies_wrapper_before_registry_lookup`: build a `WasmHostState` with capabilities `from_scheme_list("master")` and a recording `ComponentContext` whose `resolve_component` increments an `AtomicUsize` and returns `None`; create a wasmtime `Store` (config: component_model + concurrency_support) and call `store.as_context_mut().run_concurrent(async |accessor| WasmHostState::camel_call_impl(accessor, "master:l:file:/x".into(), "p".into()).await)`; assert the inner result is `Err` whose debug contains `"file"`, and the lookup counter is `0`.
- `camel_poll_denies_wrapper_before_registry_lookup`: same harness with `WasmHostState::camel_poll_impl(accessor, "master:l:file:/x".into(), 1000)`; assert `Err` contains `"file"` and lookup counter is `0`.

**Acceptance:**
- `cargo test -p camel-component-wasm --lib capabilities::tests` passes (4 helper tests + the 5 pre-existing capability tests).
- `cargo test -p camel-component-wasm --lib host_functions::tests` passes (including the two wiring tests and the pre-existing gate tests).
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0.
- R1 scenarios covered: allow=`master` denied; allow=`master,file` allowed; nested denied; malformed denied; both `camel_call` and `camel_poll`.

- [x] 2

## camel-component-wasm — invocation deadline and poll clamp (R2)

### Task 3: `camel_poll` deadline clamp (host-state field + clamp helper + `run_async_poll` wiring)

**Files:**
- `crates/components/camel-component-wasm/src/deadline.rs` (new — only `clamp_poll_timeout_ms` in this task)
- `crates/components/camel-component-wasm/src/lib.rs` (modified)
- `crates/components/camel-component-wasm/src/runtime.rs` (modified)
- `crates/components/camel-component-wasm/src/host_functions.rs` (modified)
- `crates/components/camel-component-wasm/src/stream_bridge.rs` (modified — test literals)

**Steps:**
1. Write the tests first (red): add the clamp unit tests to `deadline.rs` and the two poll wiring tests to `host_functions.rs` tests; run them and confirm failure.
2. Create `deadline.rs` with module doc "invocation deadline helpers — one instant per invocation drives enforcement and the `camel_poll` clamp" and `pub(crate) fn clamp_poll_timeout_ms(requested_ms: u32, remaining: Option<std::time::Duration>) -> u32` — `None` → `requested_ms`; `Some(r)` → `requested_ms.min(r.as_millis().min(u128::from(u32::MAX)) as u32)`.
3. Add `mod deadline;` to `crates/components/camel-component-wasm/src/lib.rs` (next to `mod cancel_guard;`).
4. `runtime.rs`: add `pub invocation_deadline: Option<tokio::time::Instant>` to `WasmHostState`; initialize `invocation_deadline: None` in `WasmRuntime::create_host_state` and in the `runtime.rs` test literal `test_wasm_host_state_creation`.
5. Add `invocation_deadline: None` to the three other struct literals: `host_functions.rs` `make_state` and `stream_bridge.rs` tests (lines ~445 and ~563).
6. `host_functions.rs`:
   - Change `run_async_poll` to take a new final parameter `invocation_deadline: Option<tokio::time::Instant>`. After `let mut poller = endpoint.polling_consumer()...` succeeds and immediately before `poller.receive`, compute:
     ```rust
     let effective_timeout_ms = crate::deadline::clamp_poll_timeout_ms(
         timeout_ms,
         invocation_deadline.map(|d| d.saturating_duration_since(tokio::time::Instant::now())),
     );
     ```
     and call `poller.receive(std::time::Duration::from_millis(effective_timeout_ms as u64))`; use `effective_timeout_ms` in the "no message received within {}ms timeout" message.
   - In `camel_poll_impl`, read the deadline from the store (`let invocation_deadline = store.with(|mut view| view.get().invocation_deadline);`) and pass it to `run_async_poll(registry, observability, uri, timeout_ms, invocation_deadline)`.
   - Update the pre-existing test caller `guest_poll_passes_live_context_to_create_endpoint` to pass `None`.

**Tests** (red first; commands `cargo test -p camel-component-wasm --lib deadline::tests` and `cargo test -p camel-component-wasm --lib host_functions::tests`):
- `clamp_poll_timeout_max_with_25ms_remaining_is_25`: `clamp_poll_timeout_ms(u32::MAX, Some(Duration::from_millis(25))) == 25`.
- `clamp_poll_timeout_expired_is_zero`: `clamp_poll_timeout_ms(u32::MAX, Some(Duration::ZERO)) == 0` and `clamp_poll_timeout_ms(100, Some(Duration::ZERO)) == 0`.
- `clamp_poll_timeout_no_deadline_unchanged`: `clamp_poll_timeout_ms(1234, None) == 1234`.
- `clamp_poll_timeout_keeps_smaller_request`: `clamp_poll_timeout_ms(10, Some(Duration::from_secs(5))) == 10`.
- `clamp_poll_timeout_saturates_remaining_to_u32_max`: `clamp_poll_timeout_ms(u32::MAX, Some(Duration::from_secs(u64::from(u32::MAX) + 10))) == u32::MAX`.
- `camel_poll_passes_remaining_deadline_clamped_to_receive` (`#[tokio::test(start_paused = true)]`): `WasmHostState` with capabilities `from_scheme_list("fake")` and `invocation_deadline = Some(tokio::time::Instant::now() + Duration::from_millis(25))`; registry resolves `fake` to a component whose endpoint's `polling_consumer()` returns a recording `PollingConsumer` (stores the `timeout` argument in `Arc<Mutex<Option<Duration>>>`, returns `Ok(Some(Exchange::new(Message::new(Body::Text("x".into())))))`). Drive `store.as_context_mut().run_concurrent(async |accessor| WasmHostState::camel_poll_impl(accessor, "fake:dest".into(), u32::MAX).await)`; assert the call is `Ok` and the recorded timeout equals `Duration::from_millis(25)`.
- `camel_poll_passes_zero_when_deadline_elapsed` (`#[tokio::test(start_paused = true)]`): same harness with `invocation_deadline = Some(tokio::time::Instant::now())`, then `tokio::time::advance(Duration::from_millis(1)).await` before driving `WasmHostState::camel_poll_impl(accessor, "fake:dest".into(), u32::MAX)`; assert the recorded timeout equals `Duration::ZERO`.

**Acceptance:**
- `cargo test -p camel-component-wasm --lib deadline::tests` passes.
- `cargo test -p camel-component-wasm --lib host_functions::tests` passes (including the two clamp wiring tests and the adapted pre-existing poll test).
- `cargo test -p camel-component-wasm --lib` passes.
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0.

- [x] 3

### Task 4: `InvokeBound` scaffold, single error-publication point, permit-before-result cleanup, and non-stream deadline wiring

**Files:**
- `crates/components/camel-component-wasm/src/deadline.rs` (modified — add `invocation_deadline`, `with_invoke_deadline_at` + tests)
- `crates/components/camel-component-wasm/src/return_stream.rs` (modified)
- `crates/components/camel-component-wasm/src/runtime.rs` (modified)
- `crates/components/camel-component-wasm/src/bean.rs` (modified)
- `crates/components/camel-component-wasm/src/wasm_plugin_context.rs` (modified — add crate-private `create_store_with_deadline`)

**Steps:**
1. Write the red tests first (see **Tests**), then implement.
2. `deadline.rs` add:
   - `pub(crate) fn invocation_deadline(timeout_secs: u64) -> tokio::time::Instant { tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs) }`
   - `pub(crate) async fn with_invoke_deadline_at<F, T, E>(deadline: tokio::time::Instant, timeout_error: E, fut: F) -> Result<T, E> where F: std::future::Future<Output = Result<T, E>>` — do NOT use `tokio::time::timeout_at` (it polls the inner future first), and do NOT rely on a biased `select!` alone (a *ready timer* is not clock expiry: tokio rounds timer deadlines up to a millisecond tick, so `Sleep` can still be pending after the deadline). Implement it as a one-line delegate `with_invoke_deadline_timer(deadline, tokio::time::sleep_until(deadline), timeout_error, fut).await` to a private `async fn with_invoke_deadline_timer<F, T, E>(deadline: tokio::time::Instant, timer: tokio::time::Sleep, timeout_error: E, fut: F) -> Result<T, E> where F: std::future::Future<Output = Result<T, E>>` (the `timer` parameter is the test seam: tests pass a timer that fires before `deadline`). The helper is a `std::future::poll_fn` over `let mut fut = std::pin::pin!(fut)`, `let mut timer = std::pin::pin!(timer)` (used only for wakeups), and `let mut timeout_error = Some(timeout_error)`; on EVERY poll:
     1. `if tokio::time::Instant::now() >= deadline { return Poll::Ready(Err(timeout_error.take().expect("timeout error taken once"))); }` — this is the authoritative expiry check BEFORE polling `fut`;
     2. `if let Poll::Ready(r) = fut.as_mut().poll(cx) { return Poll::Ready(r); }`;
     3. poll `timer.as_mut()` to register its waker: `Poll::Pending` → `Pending`; `Poll::Ready(())` with `now >= deadline` → `Ready(Err(...))`; `Poll::Ready(())` with `now < deadline` (early readiness) → `timer.as_mut().reset(deadline); cx.waker().wake_by_ref();` and `Pending`. A fired tokio `Sleep` holds no waker, so a reset followed by `Pending` without the self-wake strands the task; the self-wake makes the next poll run step 1 first and then poll the reset timer, which registers the waker.
3. `return_stream.rs`:
   - Define `pub(crate) enum InvokeBound { #[cfg(test)] Unbounded, Stall(Duration), Deadline { deadline: tokio::time::Instant, error: WasmError } }`.
   - Change `spawn_return_drain`'s `invoke_stall_timeout: Option<Duration>` to `invoke_bound: InvokeBound` and pass it through to `drive_with_drain_watchdog`.
4. `runtime.rs` `drive_with_drain_watchdog`: replace the `Option<Duration>` parameter with `invoke_bound: InvokeBound`:
   - `#[cfg(test)] InvokeBound::Unbounded`: existing `None` select arms.
   - `InvokeBound::Stall(t)`: existing `Some(t)` loop, same stall error text `WasmError::GuestPanic("wasm: invoke stalled — no input progress (upstream stalled or guest deadlocked)".into())` (existing tests assert it contains "invoke stalled").
   - `InvokeBound::Deadline { deadline, error }`: phase 1 calls a private helper `async fn deadline_phase_one<F, T>(run_fut: std::pin::Pin<&mut F>, drain_started: &Notify, deadline: tokio::time::Instant, timer: tokio::time::Sleep, error: WasmError) -> PhaseOne<T> where F: Future<Output = Result<T, WasmError>>` with `enum PhaseOne<T> { Finished(Result<T, WasmError>), HandedOff }` (both private in `runtime.rs`). The arm is `match deadline_phase_one(run_fut.as_mut(), drain_started, deadline, tokio::time::sleep_until(deadline), error).await { PhaseOne::Finished(r) => return r, PhaseOne::HandedOff => {} }`, then phase 2. The `timer` parameter is the test seam. The helper is a `std::future::poll_fn` over the passed `run_fut`, `let mut notified = std::pin::pin!(drain_started.notified())`, `let mut timer = std::pin::pin!(timer)` (wakeups only), and `let mut error = Some(error)`; on EVERY poll, in order:
     1. poll `notified.as_mut()` — if ready, a committed handoff wins even at expiry → `Poll::Ready(PhaseOne::HandedOff)`;
     2. `if tokio::time::Instant::now() >= deadline { return Poll::Ready(PhaseOne::Finished(Err(error.take().expect("timeout error taken once")))); }` — expiry wins over re-polling `run_fut`;
     3. poll `run_fut` — if ready with `r`, `Poll::Ready(PhaseOne::Finished(r))`;
     4. poll `timer.as_mut()` to register its waker: `Poll::Pending` → `Pending`. `Poll::Ready(())` → if `tokio::time::Instant::now() < deadline` (early readiness) call `timer.as_mut().reset(deadline)`; in BOTH cases call `cx.waker().wake_by_ref()` and return `Pending`. Do NOT return `Timeout` from this step: the clock may have crossed the deadline, or `drain_started` may have been notified, while step 3 polled `run_fut`; the self-wake makes the next poll check the committed handoff (step 1) first and otherwise return `Timeout` (step 2). A fired tokio `Sleep` holds no waker, so `Pending` without the self-wake strands the invocation.
     Phase 2 (drain) unchanged.
   - Update all 8 existing test call sites in `runtime.rs` tests (5× `None` → `InvokeBound::Unbounded`, 3× `Some(d)` → `InvokeBound::Stall(d)`) and the production pass-through in `return_stream.rs`; update the stale doc comments at `runtime.rs` (~505-515), `return_stream.rs` (~443-450 and ~464) describing `Option<Duration>` to describe `Unbounded`/`Stall`/`Deadline`.
5. **Single error publication in `spawn_return_drain`:**
   - In `spawn_return_drain`'s spawned task, keep the `drive_with_drain_watchdog(...)` + cancel select inside an inner scope that OWNS `pending_permit` (and the drive future, whose store drops when the watchdog returns or drops the future). The inner scope returns `(drain_result, ...)` and drops the permit at scope end.
   - Only AFTER that scope: `match &drain_result { Ok(()) => {}, Err(e) => { if let Some(tx) = take_stream_handoff_sender(&handoff_shared) { let _ = tx.send(Err(e.clone())); } write_terminal(&terminal, Err(e.clone().into())); } }`, then `completion_notify.notify_one()`. So store + permit are dropped before any error is published.
   - `runtime.rs` `process_streaming_exchange`'s `make_drive` closure and `bean.rs` `WasmBean::call`'s `make_drive` closure: DELETE the early error sends (`match &result { Err(e) => { if let Some(tx) = take_stream_handoff_sender(&handoff_drive) { let _ = tx.send(Err(e.clone())); } } }` in runtime.rs ~482-492 and the equivalent `match` in bean.rs ~275-287). The closure just returns `result`; `spawn_return_drain` publishes it after cleanup. Success handoff inside the closure stays unchanged.
6. `wasm_plugin_context.rs`: keep `pub fn create_store(&self, properties: HashMap<String, Value>) -> Store<WasmHostState>` unchanged in signature and have it delegate to a new `pub(crate) fn create_store_with_deadline(&self, properties: HashMap<String, Value>, invocation_deadline: Option<tokio::time::Instant>) -> Store<WasmHostState>` which sets `host_state.invocation_deadline = invocation_deadline` before `Store::new`.
7. `runtime.rs` `process_streaming_exchange`:
   - Extract `stream_parts` BEFORE creating the host state; compute `let deadline = crate::deadline::invocation_deadline(self.config.timeout_secs);` at the top and `let timeout_error = WasmError::Timeout { plugin: self.module_path.display().to_string(), timeout_secs: self.config.timeout_secs };`.
   - Set `host_state.invocation_deadline = if stream_parts.is_some() { None } else { Some(deadline) };` (streaming keeps the live stall window, no absolute deadline).
   - Non-stream path: wrap instantiation with `crate::deadline::with_invoke_deadline_at(deadline, timeout_error.clone(), async { Plugin::instantiate_async(&mut store, &self.component, &self.linker).await.map_err(|e| WasmError::InstantiationFailed(e.to_string())) }).await?`; streaming path keeps the plain `Plugin::instantiate_async(...).await.map_err(...)?`.
   - `invoke_bound` = `if stream_parts.is_some() { InvokeBound::Stall(Duration::from_secs(self.config.timeout_secs)) } else { InvokeBound::Deadline { deadline, error: timeout_error } }`; pass to `spawn_return_drain`.
8. `bean.rs` `WasmBean::call`: same shape — extract `stream_parts` first; compute `deadline` and `timeout_error` (`plugin: self.ctx.module_path.display().to_string()`, `timeout_secs: self.ctx.config.timeout_secs`); `let mut store = self.ctx.create_store_with_deadline(exchange.properties.clone(), if stream_parts.is_some() { None } else { Some(deadline) });`; wrap non-stream `BeanGuest::instantiate_async(&mut store, &self.ctx.component, &self.ctx.linker).await.map_err(|e| WasmError::InstantiationFailed(e.to_string()))` in `with_invoke_deadline_at(deadline, timeout_error.clone(), ...)`; pass `InvokeBound::Stall`/`InvokeBound::Deadline` to `spawn_return_drain`.

**Tests** (red first; `cargo test -p camel-component-wasm --lib`):
- `with_invoke_deadline_returns_timeout_for_pending_future` (`#[tokio::test(start_paused = true)]`): `with_invoke_deadline_at(Instant::now() + Duration::from_secs(5), WasmError::Timeout { plugin: "p.wasm".into(), timeout_secs: 5 }, std::future::pending::<Result<(), WasmError>>())` → `matches!(result, Err(WasmError::Timeout { plugin, timeout_secs }) if plugin == "p.wasm" && timeout_secs == 5)` (no `PartialEq` on `WasmError`).
- `with_invoke_deadline_expired_rejects_before_polling` (`#[tokio::test(start_paused = true)]`): deadline in the past; `fut = async { polled.store(true, SeqCst); std::future::pending::<Result<(), WasmError>>().await }`; assert `Err` is `WasmError::Timeout` AND `polled == false`.
- `with_invoke_deadline_no_second_poll_after_expiry` (`#[tokio::test(start_paused = true)]`): count polls INSIDE a `std::future::poll_fn` inner future (increment `polls: Arc<AtomicUsize>` on each poll; store `cx.waker().clone()` in an `Arc<Mutex<Option<Waker>>>`; if an `Arc<AtomicBool>` `ready` flag is set return `Poll::Ready(Ok::<(), WasmError>(()))`, else `Poll::Pending`). Pin `let fut = with_invoke_deadline_at(Instant::now() + Duration::from_secs(5), WasmError::Timeout { plugin: "x".into(), timeout_secs: 5 }, inner); tokio::pin!(fut);`. Poll it ONCE in the test task via `std::future::poll_fn(|cx| Poll::Ready(fut.as_mut().poll(cx))).await` → assert Pending and `polls == 1`. Then `tokio::time::advance(Duration::from_secs(10)).await` (without polling `fut`), set `ready = true`, take the stored `Waker` and call `.wake()`, then poll `fut` again in the test task → assert `matches!(p, Poll::Ready(Err(WasmError::Timeout { .. })))` and `polls == 1` (the inner future was NOT polled a second time).
- `with_invoke_deadline_returns_inner_value_before_deadline`: `async { Ok::<u32, WasmError>(42) }` with a 5 s deadline → `Ok(42)`.
- Test waker: `deadline.rs` adds `#[cfg(test)] #[derive(Default)] pub(crate) struct WakeCounter(pub(crate) std::sync::atomic::AtomicUsize)` with `impl std::task::Wake for WakeCounter` (`wake` and `wake_by_ref` both `fetch_add(1, SeqCst)`); tests build `let counter = Arc::new(WakeCounter::default()); let waker = std::task::Waker::from(counter.clone()); let mut cx = std::task::Context::from_waker(&waker);` and poll pinned futures with `fut.as_mut().poll(&mut cx)`.
- `with_invoke_deadline_early_timer_rearms_and_self_wakes` (`#[tokio::test(start_paused = true)]`): `let start = Instant::now();` inner = `std::future::poll_fn` that increments `polls: Arc<AtomicUsize>` and always returns `Poll::<Result<(), WasmError>>::Pending` WITHOUT storing the waker; `let fut = with_invoke_deadline_timer(start + Duration::from_secs(5), tokio::time::sleep_until(start + Duration::from_secs(1)), WasmError::Timeout { plugin: "x".into(), timeout_secs: 5 }, inner); tokio::pin!(fut);`. Sequence: poll 1 → `Pending`, `polls == 1`, `wakes == 0`; `tokio::time::advance(Duration::from_secs(2)).await` → `wakes == 1` (timer fired); poll 2 → `Pending`, `polls == 2`, `wakes == 2` (early-readiness self-wake); poll 3 → `Pending`, `polls == 3`, `wakes == 2` (reset timer registered, not yet ready); `tokio::time::advance(Duration::from_secs(4)).await` → `wakes == 3` (the re-armed timer delivered a wake: no strand); poll 4 → `matches!(p, Poll::Ready(Err(WasmError::Timeout { .. })))` and `polls == 3`.
- `spawn_return_drain_deadline_releases_permit_before_result` (`#[tokio::test(start_paused = true)]`): `Semaphore::new(1)`, only permit moved into `spawn_return_drain`; make_drive future holds a drop-probe guard setting `AtomicBool` on Drop then awaits `std::future::pending::<()>().await` (final expression `Ok::<(), WasmError>(())`); `InvokeBound::Deadline { deadline: Instant::now() + Duration::from_secs(5), error: WasmError::Timeout { plugin: "probe.wasm".into(), timeout_secs: 5 } }`, `no_progress_timeout = 60s`. Assert `matches!(result, Err(WasmError::Timeout { plugin, timeout_secs }) if plugin == "probe.wasm" && timeout_secs == 5)`; `drop_probe == true`; `sem.try_acquire_owned().is_ok()`.
- `spawn_return_drain_inner_error_releases_permit_before_result` (`#[tokio::test(start_paused = true)]`): permit held; make_drive returns `Err(WasmError::Timeout { plugin: "inner".into(), timeout_secs: 7 })` immediately (no watchdog trip); assert result matches that error, permit `try_acquire_owned().is_ok()` after spawn_return_drain returns (single publication point after cleanup).
- `spawn_return_drain_handoff_before_deadline_keeps_draining` (`#[tokio::test(start_paused = true)]`): permit held; make_drive notifies `drain_started`, sends `Ok(((), None, StreamMetadata::default()))` via `take_stream_handoff_sender::<()>(&handoff_shared)`, sets `completed` after `tokio::time::sleep(Duration::from_secs(20)).await`; deadline = now + 5 s, `no_progress_timeout = 60s`, `completion_notify = Some(notify)`. Assert: handoff returns `Ok` before deadline; after `tokio::time::advance(Duration::from_secs(10)).await; yield_now().await` the drive is still running and `sem.try_acquire_owned().is_err()`; after advancing to 20 s and awaiting `notify.notified()`, drive completed and `sem.try_acquire_owned().is_ok()`.
- `invoke_deadline_trips_on_pending_future` (`#[tokio::test(start_paused = true)]`): drive = `std::future::pending::<Result<(), WasmError>>()`; `drive_with_drain_watchdog(drive, &progress, &drain_started, Duration::from_secs(60), InvokeBound::Deadline { deadline: Instant::now() + Duration::from_secs(5), error: WasmError::Timeout { plugin: "p".into(), timeout_secs: 5 } })` → `matches!(result, Err(WasmError::Timeout { plugin, timeout_secs }) if plugin == "p" && timeout_secs == 5)`.
- `invoke_deadline_expired_rejects_before_polling` (`#[tokio::test(start_paused = true)]`): deadline in the past; drive future sets `polled` flag then awaits `std::future::pending::<Result<(), WasmError>>()`; assert `Err` Timeout and `polled == false`.
- `invoke_deadline_handoff_priority_over_expiry` (`#[tokio::test(start_paused = true)]`): deadline in the past; `drain_started` already notified before calling; drive future returns `Ok::<i32, WasmError>(42)`; assert result is `Ok(42)` (committed handoff wins over expiry; phase 2 runs the drained future).
- `invoke_deadline_no_second_poll_after_expiry` (`#[tokio::test(start_paused = true)]`): same manual-poll harness at the watchdog level: drive = `poll_fn` counting polls, storing its waker, returning Ready when `ready` flag set; pin `let fut = drive_with_drain_watchdog(drive, &progress, &drain_started, Duration::from_secs(60), InvokeBound::Deadline { deadline: Instant::now() + Duration::from_secs(5), error: WasmError::Timeout { plugin: "p".into(), timeout_secs: 5 } }); tokio::pin!(fut);`; poll once in the test task → Pending, `polls == 1`; `tokio::time::advance(Duration::from_secs(10)).await`; set `ready = true`; wake the stored waker; poll `fut` again → `matches!(p, Poll::Ready(Err(WasmError::Timeout { .. })))` and `polls == 1` (phase 1 checks committed handoff, then `Instant::now() >= deadline`, before re-polling the drive).
- `invoke_deadline_early_timer_rearms_and_self_wakes` (`#[tokio::test(start_paused = true)]`): same sequence and assertions as `with_invoke_deadline_early_timer_rearms_and_self_wakes`, at the phase-1 level: `let drain_started = Notify::new();` drive = counting `poll_fn` that always returns `Poll::<Result<(), WasmError>>::Pending` without storing the waker, `tokio::pin!(drive);` `let fut = deadline_phase_one(drive.as_mut(), &drain_started, start + Duration::from_secs(5), tokio::time::sleep_until(start + Duration::from_secs(1)), WasmError::Timeout { plugin: "p".into(), timeout_secs: 5 }); tokio::pin!(fut);`; poll 4 → `matches!(p, Poll::Ready(PhaseOne::Finished(Err(WasmError::Timeout { .. }))))` and `polls == 3`.
- `invoke_deadline_timer_ready_rechecks_handoff_first` (`#[tokio::test(start_paused = true)]`): `let drain_started = Arc::new(Notify::new());` drive = counting `poll_fn` that calls `drain_started.notify_one()` on its 2nd poll and always returns `Pending`; `deadline_phase_one(drive.as_mut(), &drain_started, start + Duration::from_secs(5), tokio::time::sleep_until(start + Duration::from_secs(1)), WasmError::Timeout { plugin: "p".into(), timeout_secs: 5 })` pinned. Sequence: poll 1 → `Pending`; `tokio::time::advance(Duration::from_secs(2)).await`; poll 2 → `Pending` (the timer is Ready in step 4 after the drive committed the handoff in step 3); poll 3 → `matches!(p, Poll::Ready(PhaseOne::HandedOff))` and `polls == 2` (handoff checked first; drive not re-polled).
- Existing watchdog tests (`drain_watchdog_*`, `cancel_completes_drive_select_without_hang`, `invoke_stall_*`) stay green with updated `InvokeBound` values; P-23 probe `dropping_pending_run_concurrent_is_cancellation_safe` stays green.

**Acceptance:**
- `cargo test -p camel-component-wasm --lib runtime::tests` passes.
- `cargo test -p camel-component-wasm --lib` passes (bean/policy lib tests unchanged).
- `cargo test -p camel-component-wasm --test streaming_integration` passes (streaming watchdog contract intact).
- `cargo test -p camel-component-wasm --test bean_camel_call_observability` passes.
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0 (no dead-code: `invocation_deadline`/`with_invoke_deadline_at`/`with_invoke_deadline_timer`/`deadline_phase_one` have production callers; `Unbounded` and `WakeCounter` are `#[cfg(test)]`).

- [x] 4

### Task 5: Apply the absolute deadline to the remaining invocation paths + docs

**Files:**
- `crates/components/camel-component-wasm/src/runtime.rs` (modified — `call_process`, `call_init_once`)
- `crates/components/camel-component-wasm/src/wasm_plugin_context.rs` (modified — `new`/`new_bean` init + `call_methods`)
- `crates/components/camel-component-wasm/src/security_policy.rs` (modified)
- `crates/components/camel-component-wasm/src/authorization_policy.rs` (modified)
- `crates/components/camel-component-wasm/README.md` (modified)

**Steps:**
1. `WasmRuntime::call_process`: compute `deadline = crate::deadline::invocation_deadline(self.config.timeout_secs)` at function start; set `host_state.invocation_deadline = Some(deadline)`; build `timeout_error = WasmError::Timeout { plugin: self.module_path.display().to_string(), timeout_secs: self.config.timeout_secs }`; wrap instantiation as `crate::deadline::with_invoke_deadline_at(deadline, timeout_error.clone(), async { Plugin::instantiate_async(&mut store, &self.component, &self.linker).await.map_err(|e| WasmError::InstantiationFailed(e.to_string())) }).await?`; wrap the existing `crate::error::peel_concurrent(store.as_context_mut().run_concurrent(async |accessor| plugin.call_process(accessor, exchange).await).await, |e| self.classify_error(e), |e| self.classify_error(e))` call in `crate::deadline::with_invoke_deadline_at(deadline, timeout_error, async move { that peel_concurrent call verbatim })`.
2. `WasmRuntime::call_init_once`: same pattern (deadline at start; host-state field; instantiate + the `peel_concurrent(store.as_context_mut().run_concurrent(async |accessor| plugin.call_init(accessor).await).await, |e| self.classify_error(e), |e| self.classify_error(e))` call wrapped with the same deadline; the existing inner `Result<(), String>` handling after the peek stays unchanged).
3. `wasm_plugin_context.rs`:
   - `new`: one `deadline = crate::deadline::invocation_deadline(ctx.config.timeout_secs)` before the store block; set `host_state.invocation_deadline = Some(deadline)`; build `timeout_error = WasmError::Timeout { plugin: ctx.module_path.display().to_string(), timeout_secs: ctx.config.timeout_secs }`; wrap `AuthorizationPolicy::instantiate_async(&mut store, &ctx.component, &ctx.linker).await.map_err(|e| WasmError::InstantiationFailed(e.to_string()))` and the existing `crate::error::peel_concurrent(store.as_context_mut().run_concurrent(async |accessor| plugin.call_init(accessor, config_pairs).await).await, |e| WasmError::GuestPanic(e.to_string()), |_e| WasmError::GuestPanic("plugin init() trapped".to_string()))` call, each with `crate::deadline::with_invoke_deadline_at(deadline, timeout_error.clone(), the_future).await?` (wrap the future expression verbatim as the third argument).
   - `new_bean`: one shared `deadline` for the whole store block (instantiation, `call_init`, AND `call_methods`); set `host_state.invocation_deadline = Some(deadline)`; wrap `Bean::instantiate_async(...).await.map_err(...)`, the `call_init` `run_concurrent` peel call, and the `call_methods` `run_concurrent` peel call each with `with_invoke_deadline_at(deadline, timeout_error.clone(), the_future).await?` using the same `timeout_error` value.
4. `security_policy.rs::evaluate`: compute `deadline = crate::deadline::invocation_deadline(self.ctx.config.timeout_secs)` before `self.ctx.create_store_with_deadline(exchange.properties.clone(), Some(deadline))`; build `timeout_wasm = WasmError::Timeout { plugin: self.ctx.module_path.display().to_string(), timeout_secs: self.ctx.config.timeout_secs }` and `timeout_camel = CamelError::ProcessorError(format!("wasm authorization policy evaluate failed: {timeout_wasm:?}"))`; wrap (a) the existing `AuthorizationPolicyGuest::instantiate_async(&mut store, &self.ctx.component, &self.ctx.linker).await.map_err(|e| WasmError::InstantiationFailed(e.to_string()))` with `with_invoke_deadline_at(deadline, timeout_wasm, the_future).await` (keep the `?` conversion to `CamelError`), and (b) the existing `peel_concurrent(store.as_context_mut().run_concurrent(async |accessor| plugin.call_evaluate(accessor, sp_exchange).await).await, |e| { let wasm_err = self.ctx.classify_error(e); CamelError::ProcessorError(format!("wasm authorization policy evaluate failed: {wasm_err:?}")) }, |e| CamelError::ProcessorError(format!("wasm authorization policy evaluate trapped: {e}")))` call with `with_invoke_deadline_at(deadline, timeout_camel, the_call).await?`.
5. `authorization_policy.rs::evaluate`: compute `deadline`; `self.ctx.create_store_with_deadline(synthetic.properties.clone(), Some(deadline))`; `timeout_wasm` + `timeout_auth = AuthError::ProviderUnavailable(format!("wasm authorization policy evaluate failed: {timeout_wasm:?}"))`; wrap the existing `AuthorizationPolicyGuest::instantiate_async(...).await.map_err(|e| AuthError::ProviderUnavailable(format!("wasm authorization policy instantiation failed: {e}")))` future with `with_invoke_deadline_at(deadline, timeout_auth.clone(), the_future).await?`, and the existing `peel_concurrent(store.as_context_mut().run_concurrent(async |accessor| plugin.call_evaluate(accessor, ap_exchange).await).await, |e| { let wasm_err = self.ctx.classify_error(e); AuthError::ProviderUnavailable(format!("wasm authorization policy evaluate failed: {wasm_err:?}")) }, |e| AuthError::ProviderUnavailable(format!("wasm authorization policy evaluate trapped: {e}")))` call with `with_invoke_deadline_at(deadline, timeout_auth, the_call).await?`.
6. Leave `source_consumer.rs` `call_run` unchanged (long-lived listener; documented exclusion).
7. `README.md`: update the `timeout` option row (~line 42) and the timeout paragraph (~216-220) to state that `timeout_secs` bounds every non-streaming invocation by a wall-clock deadline (instantiation through guest, including host awaits), the streaming-input path keeps the progress-reset stall window, `camel_poll`'s guest timeout is clamped to the remaining deadline, and the source world keeps its own cancel/epoch tripwire.

**Tests:**
- Existing suites stay green: `cargo test -p camel-component-wasm --lib` and `cargo test -p camel-component-wasm --test bean_camel_call_observability`.
- Task 3/4 helper tests (`with_invoke_deadline_*`, clamp wiring, spawn deadline) cover the shared primitives used by these paths.
- Task 6's end-to-end test covers the bean invoke path with a real stalled host call.

**Acceptance:**
- `cargo test -p camel-component-wasm --lib` passes.
- `cargo test -p camel-component-wasm --test bean_camel_call_observability` passes.
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0.
- Every `run_concurrent` in `runtime.rs`, `bean.rs`, `wasm_plugin_context.rs`, `security_policy.rs`, `authorization_policy.rs` is either inside `with_invoke_deadline_at` or inside `spawn_return_drain` with an `InvokeBound` (verify each call site; `source_consumer.rs::call_run` is the documented exception).
- `cargo xtask lint-secrets` exits 0 (no raw URI in new error messages).

- [x] 5

### Task 6: End-to-end bean-fixture deadline test

**Files:**
- `crates/components/camel-component-wasm/tests/invocation_deadline.rs` (new)

**Steps:**
1. Create a test binary that drives the prebuilt `tests/fixtures/camel-call-bean-guest.wasm` fixture (same path helper as `tests/bean_camel_call_observability.rs`).
2. Implement a minimal `ComponentContext` whose `resolve_component` returns:
   - for scheme `"stall"`: a `Component` whose endpoint's `create_producer` returns a tower `Service` whose `call` future is `std::future::pending().await`;
   - for scheme `"ok"`: a `Component` whose producer sets `output = Some(Message::new(Body::Text("ok-reply")))`.
3. Build `WasmConfig { allow_call_schemes: "stall,ok".to_string(), timeout_secs: 1, ..WasmConfig::default() }` and `WasmBean::new(bean_fixture(), config, ctx, HashMap::new())`.
4. Test `bean_invoke_deadline_drops_pending_host_call` with `#[tokio::test(start_paused = true)]`:
   - Wrap the FIRST call in an independent paused-time guard: `let first = tokio::time::timeout(Duration::from_secs(5), bean.call("call", &mut exchange)).await.expect("bean call must be bounded by the deadline, not hang")`; then assert `matches!(&first, Err(CamelError::ProcessorError(msg)) if msg.contains("timed out after 1s"))` (so a missing implementation fails red instead of hanging).
   - Then a second exchange with `Body::Text("ok:probe")` on the same bean: `bean.call("call", &mut exchange).await` is `Ok(())` and `exchange.input.body == Body::Text("ok-reply".into())` (engine usable after the dropped invocation, no panic).

**Tests:**
- `bean_invoke_deadline_drops_pending_host_call`: setup as above → first call stalled under the guard, second call succeeds → asserts error text contains `"timed out after 1s"` and second body equals `"ok-reply"`. command: `cargo test -p camel-component-wasm --test invocation_deadline`. expected: passes after Tasks 2-5; fails red before (guard elapsed / assertion).

**Acceptance:**
- `cargo test -p camel-component-wasm --test invocation_deadline` passes.
- `cargo test -p camel-component-wasm --lib` passes.
- `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exits 0.

- [x] 6
