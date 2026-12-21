# Tasks: validator-reseed-cache-desync

Single phase: `design.md` records no `## Phases` split. Scope-check: one coherent
`camel-component-validator` bugfix, with one implementation task owning the code change, the two
test-seam additions, the four new tests, the two existing test updates, `CONTEXT.md`, and the
dev-only `Cargo.toml` capture dependency. No Runtime, DSL, Services, Languages, Functions, Java
bridge, wire protocol, public API, or configuration surface is touched.

## camel-component-validator

### Task 1.1: Clear the retained schema cache on failed reseed and pin the contract with six deterministic tests

**Files:**
- `crates/components/camel-validator/src/xsd_bridge.rs` (modified)
- `crates/components/camel-validator/Cargo.toml` (modified)
- `crates/components/camel-validator/CONTEXT.md` (modified)
- `Cargo.lock` (modified — metadata only: the `camel-component-validator` package dependency list adds the existing workspace `tracing-test` dev dependency; no other package entry, version, or resolution may change)

**Steps:**
1. In `XsdBridgeBackend::reseed_with_channel` (`crates/components/camel-validator/src/xsd_bridge.rs`),
   change only the existing `if let Err(e) = outcome` arm (around L593-601): add
   `self.schemas.clear();` before `return Err(e);` in that same branch, beside the existing
   `increment_errors(rid, "e:validator:reconnect-reseed")` metric call and the existing
   `error!(schema_id = %schema_id, error = %e, "re-seed schema failed after reconnect")` call.
   This single branch covers every reseed error surface: `request.check_encoded_size()?`,
   `self.rpc.register_schema(channel.clone(), request).await?`, and
   `response.error.map(ValidatorError::from_bridge_error)`. Keep `return Err(e)` unchanged: do
   not remap, wrap, or replace the error; keep the metric conditional on configured observability,
   emitted once; keep the `error!` call once; keep the success path, snapshot collection, and
   `Ok(())` unchanged. Add no locks, retries, timeouts, or configuration. Update the
   `reseed_with_channel` doc comment to state that the first failure clears the retained schema
   cache before surfacing the original error (the failed set and any acknowledged prefix belong
   to a stopped or no-longer-fully-seeded process), and add a short comment on the clear line.
2. In `crates/components/camel-validator/CONTEXT.md`, add a "Failed reseed" section recording the
   rule: any failed `reseed_with_channel` registration clears the entire `schemas` cache before
   returning the exact original error, while preserving the error value/source/retryability
   classification, the one error log, and the one `e:validator:reconnect-reseed` metric when
   observability is configured. Record the launch/detached split: only `launch_and_seed` stops
   the failed replacement process, sets `BridgeState::Degraded`, leaves the channel unpublished,
   and leaves the generation unchanged; detached `on_reconnect` performs no lifecycle actions
   and creates no new generation. Record failed-launch recovery: the next generation starts
   empty and schemas register on demand, including children, before validation; fresh
   registrations after a detached failure may remain in the published generation and replay on
   a later restart. Record that a failed reseed is not a refusal-cache lifecycle event: the
   refusal memo is untouched by a failed launch/publication, and the existing refusal-cache
   clearing rules (successful generation publication, combined-bound eviction, and limit shrink)
   remain unchanged. Do not state that clearing happens only on successful publication.
3. In `crates/components/camel-validator/Cargo.toml` `[dev-dependencies]` only: change the
   existing `camel-component-api` entry to
   `camel-component-api = { workspace = true, features = ["test-support", "traced-test-capture"] }`
   and add `tracing-test = { workspace = true, features = ["no-env-filter"] }` beside it so the
   `#[tracing_test::traced_test]` macro and the existing `traced` log-capture helpers compile in
   tests. If Cargo updates `Cargo.lock`, verify `git diff -- Cargo.lock` contains only the
   `camel-component-validator` package dependency-list addition of existing `tracing-test`
   (no other package entry, version, checksum, or resolution change). Do not change any
   `[dependencies]` entry or add a production edge.
4. Extend the existing test `MockRpc` in `crates/components/camel-validator/src/xsd_bridge.rs`
   with the two opt-in seams below. Keep `MockRpc::new(validate_ok: bool) -> Self` all-success
   and unchanged for every existing test: `fail_on_call: None`, `state_aware: false`,
   `registered_ids: Arc::new(StdMutex::new(Vec::new()))`.
   - Add fields `fail_on_call: Option<usize>`, `state_aware: bool`, and
     `registered_ids: Arc<StdMutex<Vec<String>>>` to `MockRpc`. Add builder methods
     `fn with_ordinal_failure(mut self, call: usize) -> Self` (sets `self.fail_on_call =
     Some(call)`) and `fn with_state_aware(mut self) -> Self` (sets `self.state_aware = true`).
     Add `fn simulate_new_process(&self)` (clears `self.registered_ids`, lock expected message
     `"registered ids lock"`) and `fn registered_ids(&self) -> Vec<String>` (returns a clone of
     the locked vector).
   - In `MockRpc::register_schema`, compute `let call = self.register_calls.fetch_add(1,
     Ordering::SeqCst) + 1;` after the call counter, push `request.clone()` into `captured`,
     and call `self.signal.notify_one()` on every call exactly as today. If
     `self.fail_on_call == Some(call)`, return
     `Err(ValidatorError::transport_with_source("xml-bridge register_schema RPC failed",
     tonic::Status::unavailable("test connection lost")))` without recording an acknowledgement.
     Otherwise push `request.schema_id.clone()` into `self.registered_ids` under the
     `"registered ids lock"` and return the existing `Ok(RegisterSchemaResponse {
     schema_id: request.schema_id, error: None })`. Ordinal dispatch is independent of the
     `DashMap` iteration order: call 1 is always acknowledged, call 2 is always the tonic
     `Unavailable` failure.
   - In `MockRpc::validate_with`, when `self.state_aware` is true and
     `!self.registered_ids.lock().expect("registered ids lock").contains(&request.schema_id)`,
     return `Err(ValidatorError::transport_with_source("xml-bridge validate_with RPC failed",
     tonic::Status::not_found(format!("unregistered schema_id {}", request.schema_id))))`.
     Otherwise return the existing `ValidateResponse { valid: self.validate_ok, errors:
     Vec::new(), error: None }`. The `not_found` status is not `Unavailable`, so
     `XsdBridgeBackend::validate` propagates it without a restart. With `state_aware: false`
     (the default), `validate_with` behavior is byte-for-byte the existing behavior.
5. Add the four new tests and edit the two existing tests in the `mod tests` subtree of
   `crates/components/camel-validator/src/xsd_bridge.rs` exactly as specified in **Tests**.
   Place `reseed_partial_failure_clears_cache_keeps_error_logs_once` at top-level `mod tests`;
   place `reconnect_reseed_failure_clears_without_lifecycle_or_generation_change` and
   `cleared_reseed_registers_on_demand_before_validate` inside `mod generations` (reusing its
   `CountingLauncher`, `lazy_channel`, `sample_set`, `MockRpc` via `use super::*`); place
   `failed_launch_preserves_refusal_memo_until_successful_publication` inside `mod refusal_cache`
   (reusing `refusal_rpc`, `refusal_outcome`, `gated_fixture`). Test 3 is also a captured-log test:
   put `#[tracing_test::traced_test]` directly above `#[tokio::test]` on test 3 as well as tests
   1 and 2 (all three captured-log tests), with `#[allow(clippy::await_holding_lock)]` above
   the attribute stack because the std mutex guard `lock_log_capture()` is deliberately held
   across the awaited reseed, matching the existing pattern in `camel-platform-kubernetes`. Use
   no `tokio::time::sleep` or `std::thread::sleep`; use the existing
   `wait_for_register_calls` `Notify` helper plus a `Duration::from_secs(2)`
   `tokio::time::timeout` future containing a `tokio::task::yield_now()` poll loop for the
   detached-task cache-empty wait.
6. Run the commands in **Acceptance** from the feature worktree under `nix develop -c` when
   `$IN_NIX_SHELL` is unset. Do not edit outside the listed source, manifest, doc, and narrow
   lockfile metadata paths and do not commit.

**Tests:** (executable specs; all run from the feature worktree with `nix develop -c` when needed)

1. `reseed_partial_failure_clears_cache_keeps_error_logs_once` (new; `xsd_bridge::tests`):
   - Attributes: `#[allow(clippy::await_holding_lock)]`, then
     `#[tracing_test::traced_test]` directly above `#[tokio::test]` (traced attribute always
     above the tokio attribute).
   - Setup: `use camel_component_api::test_support::RecordingRuntimeObservability;` and
     `use camel_component_api::test_support::log_capture::traced::{captured_records_containing,
     clear_captured_logs, lock_log_capture};` inside the test body. Build `Arc::new(MockRpc::new(true)
     .with_ordinal_failure(2))`, call `test_backend(&rpc)` (this uses the published generation-1
     `for_test` channel and state), call `backend.set_observability(obs.clone(),
     "reseed-route".to_string())` with `let obs = RecordingRuntimeObservability::new(false);`,
     and insert two retained schemas directly into `backend.schemas`: `"xsd-reseed-log-a"` with
     `Arc::new(sample_set(b"<xsd:log-a/>"))` and `"xsd-reseed-log-b"` with
     `Arc::new(sample_set(b"<xsd:log-b/>"))`. Acquire `let _guard = lock_log_capture();` then call
     `clear_captured_logs();` before invoking the reseed.
   - Action: `let err = backend.reseed_with_channel(&lazy_channel()).await.expect_err("failed
     reseed must return the transport error");` then inspect the snapshot order from
     `rpc.captured.lock().expect("capture lock")`: `captured.len() == 2`,
     `let acknowledged_id = captured[0].schema_id.clone();`,
     `let failed_id = captured[1].schema_id.clone();`. Assert call 1 was acknowledged and call 2
     was not: `assert_eq!(rpc.registered_ids(), vec![acknowledged_id]);` and
     `assert!(!rpc.registered_ids().contains(&failed_id));`.
   - Assert: the returned error is exactly retryable and preserves variant/message/source:
     `assert!(XsdBridgeBackend::is_transport_retryable(&err));` and match
     `ValidatorError::Transport { message, source: Some(source) }` with `message ==
     "xml-bridge register_schema RPC failed"` and `source.downcast_ref::<tonic::Status>()`
     yielding `status.code() == tonic::Code::Unavailable` and `status.message() == "test
     connection lost"`; any other variant panics. Assert `backend.schemas.is_empty()` with message
     `"failed reseed must clear both the acknowledged prefix and failing set"`. Assert
     `obs.errors() == vec![("reseed-route".to_string(),
     "e:validator:reconnect-reseed".to_string())]` (exactly one increment). Assert
     `let records = captured_records_containing(&[" ERROR ", "re-seed schema failed after
     reconnect", failed_id.as_str()]);` has `records.len() == 1`, and that `records[0]` contains
     `format!("schema_id={failed_id}")` and `"error="` (and specifically the message text
     `"xml-bridge register_schema RPC failed"`). The unique schema ids plus the `failed_id`
     needle keep the count scoped to this reseed despite concurrent sibling tests.
   - Command: `cargo test -p camel-component-validator --lib xsd_bridge::tests::reseed_partial_failure_clears_cache_keeps_error_logs_once -- --exact --nocapture`
   - Expected red (before implementation): fails at `backend.schemas.is_empty()` because the
     failed reseed leaves both retained sets in `schemas`. Expected green (after implementation):
     passes all assertions with one log record and one metric tuple.

2. `reconnect_reseed_failure_clears_without_lifecycle_or_generation_change` (new;
   `xsd_bridge::tests::generations`):
   - Attributes: `#[allow(clippy::await_holding_lock)]`, then
     `#[tracing_test::traced_test]` directly above `#[tokio::test]` (traced attribute always
     above the tokio attribute).
   - Setup: inside the test body import `RecordingRuntimeObservability` and the three `traced`
     helpers as in test 1. Build `let rpc = Arc::new(MockRpc::new(true).with_ordinal_failure(2));`,
     then `let mut backend = XsdBridgeBackend::for_test(rpc.clone(), lazy_channel());` and replace
     `backend.launcher` with
     `Arc::new(CountingLauncher { launches: AtomicUsize::new(0), stops: AtomicUsize::new(0),
     events: Arc::new(StdMutex::new(Vec::new())) })`, keeping a clone as `launcher`. Insert
     retained schemas `"xsd-reconnect-log-a"` and `"xsd-reconnect-log-b"` directly into
     `backend.schemas` with `sample_set(b"<xsd:reconnect-a/>")` and
     `sample_set(b"<xsd:reconnect-b/>")`. Assert the starting published state:
     `backend.generation.load(Ordering::SeqCst) == 1`,
     `backend.channel.read().await.as_ref().expect("published generation 1").generation == 1`,
     and `matches!(*backend.slot.state_rx.borrow(), BridgeState::Ready { .. })`. Configure
     observability with `let obs = RecordingRuntimeObservability::new(false);
     backend.set_observability(obs.clone(), "reconnect-route".to_string());`. Acquire
     `let _guard = lock_log_capture();` and `clear_captured_logs();`.
   - Action: call `backend.on_reconnect(&lazy_channel()).expect("reconnect hook must accept")`.
     Wait for the spawned task's RPCs with the existing
     `wait_for_register_calls(&rpc, 2).await;` (deadline-bounded via the mock `Notify`). Read
     `let failed_id = rpc.captured.lock().expect("capture lock")[1].schema_id.clone();`. Then wait
     deadline-bounded with
     `tokio::time::timeout(Duration::from_secs(2), async { loop { let cleared =
     backend.schemas.is_empty(); let metered = !obs.errors().is_empty(); let logged =
     !captured_records_containing(&[" ERROR ", "re-seed schema failed after reconnect",
     failed_id.as_str()]).is_empty(); if cleared && metered && logged { break; }
     tokio::task::yield_now().await; } }).await.expect("detached reconnect reseed must clear
     the cache within the deadline");`. This uses no sleep and never waits unboundedly.
   - Assert: call 1 was acknowledged and call 2 failed (`rpc.registered_ids().len() == 1` and
     `!rpc.registered_ids().contains(&failed_id)`). Assert `backend.schemas.is_empty()`. Assert
     the detached path did not create a generation or run lifecycle actions:
     `backend.generation.load(Ordering::SeqCst) == 1`, the channel is still `Some` with
     `generation == 1`, `matches!(*backend.slot.state_rx.borrow(), BridgeState::Ready { .. })`,
     `launcher.launches.load(Ordering::SeqCst) == 0`,
     `launcher.stops.load(Ordering::SeqCst) == 0`, and the launcher event vector is empty
     (no stop, no `Degraded` transition, no launch). Assert exactly one metric tuple:
     `obs.errors() == vec![("reconnect-route".to_string(),
     "e:validator:reconnect-reseed".to_string())]`. Assert exactly one ERROR record matching
     `[" ERROR ", "re-seed schema failed after reconnect", failed_id.as_str()]`, and that the
     record contains `format!("schema_id={failed_id}")` and `"error="`.
   - Command: `cargo test -p camel-component-validator --lib xsd_bridge::tests::generations::reconnect_reseed_failure_clears_without_lifecycle_or_generation_change -- --exact --nocapture`
   - Expected red (before implementation): the deadline wait times out because the detached
     failure leaves the two retained schemas in `schemas` (the loop never observes `cleared`).
     Expected green (after implementation): completes inside the 2-second deadline and every
     assertion passes.

3. `generations::failed_reseed_unpublishes_and_next_call_reseeds` (existing update;
   `xsd_bridge::tests::generations`):
   - Attributes: `#[allow(clippy::await_holding_lock)]`, then
     `#[tracing_test::traced_test]` directly above `#[tokio::test]` (traced attribute always
     above the tokio attribute; this is the third captured-log test).
   - Setup: inside the test body import `RecordingRuntimeObservability` and the three `traced`
     helpers as in test 1. Change the existing fixture from `GatedRpc::new(vec![], 1)` to
     `GatedRpc::new(vec![], 2)`, so ordinal call 1 is acknowledged and ordinal call 2 fails
     with the existing `GatedRpc` error construction
     `ValidatorError::transport_with_source("test reseed transport failure",
     tonic::Status::unavailable("test connection lost"))` (do not add a new error API). Keep
     `fixture(&rpc)` and replace the shared ids with unique retained schemas
     `retain(&backend, "xsd-launch-log-a")` and `retain(&backend, "xsd-launch-log-b")` so the log
     filter cannot overlap sibling tests. Configure `let obs = RecordingRuntimeObservability::new(false);
     backend.set_observability(obs.clone(), "launch-route".to_string());`. Acquire
     `let _guard = lock_log_capture();` then `clear_captured_logs();` before `restart_bridge`.
   - Action: `let err = backend.restart_bridge(1).await.expect_err("first reseed fails at second call");`.
     Read `let events = rpc.events.lock().expect("events lock").clone();`; collect events
     starting with `"ack:"` and assert exactly one (call 1 acknowledged) and collect events
     starting with `"register:"` and assert exactly two (call 1 acknowledged, call 2 failed).
     Derive `acknowledged_id` from the sole `"ack:1:<id>"` event and `failed_id` from the
      `"register:2:<id>"` event via `rsplit(':').next().expect("event contains schema id")`,
      yielding `&str` values; assert `acknowledged_id != failed_id`,
     and assert an event exactly `"fail:2"` exists. Assert `rpc.calls.load(Ordering::SeqCst)
     == 2` (call 1 ack plus call 2 failure) and that the retained ids are exactly those two
     unique ids.
   - Assert: the returned error is exact and retryable:
     `assert!(XsdBridgeBackend::is_transport_retryable(&err));` and match
     `ValidatorError::Transport { message, source: Some(source) }` with
     `message == "test reseed transport failure"`, and
     `source.downcast_ref::<tonic::Status>()` yielding
     `status.code() == tonic::Code::Unavailable` and
     `status.message() == "test connection lost"`; any other variant panics. Assert
     `backend.schemas.is_empty()` with message `"failed reseed must clear the retained schema
     cache"`. Assert `backend.generation.load(Ordering::SeqCst) == 1` (no generation bump).
     Assert the existing launch-failure effects: `matches!(*backend.slot.state_rx.borrow(),
     BridgeState::Degraded(_))`, `backend.channel.read().await.is_none()` (unpublished),
     `backend.slot.process.lock().await.is_none()`, and
     `launcher.stops.load(Ordering::SeqCst) == 2` (old and failed replacement stopped). Assert
     exactly one metric tuple:
     `obs.errors() == vec![("launch-route".to_string(),
     "e:validator:reconnect-reseed".to_string())]`. Assert exactly one scoped ERROR record:
     `let records = captured_records_containing(&[" ERROR ", "re-seed schema failed after
      reconnect", failed_id]);` has `records.len() == 1`, and `records[0]` contains
      `format!("schema_id={failed_id}")`, `"error="`, and
     `"test reseed transport failure"`; unique schema ids keep the count scoped to this test.
   - Recovery: call `let ready = backend.ensure_bridge_ready().await.unwrap();` and assert
     `ready.generation == 2`, the published channel generation is `2`, the state is
     `BridgeState::Ready { .. }`, and `launcher.launches.load(Ordering::SeqCst) == 2`. Read the
     updated event vector and assert zero further replay occurred: `rpc.calls.load(Ordering::SeqCst)
     == 2` total (the original ack plus failure; no replay register), exactly one `"ack:"` event
     (still call 1), exactly two `"register:"` events, and one `"fail:"` event (still call 2).
     Remove the old `rpc.calls == 3` and acknowledged `["xsd-a", "xsd-b"]` replay assertions.
   - Command: `cargo test -p camel-component-validator --lib xsd_bridge::tests::generations::failed_reseed_unpublishes_and_next_call_reseeds -- --exact --nocapture`
   - Expected red (before implementation): fails at `backend.schemas.is_empty()` after the
     failed launch (old behavior retains two entries); recovery would also perform two replay
     RPCs, leaving `rpc.calls == 4` and three ack events instead of `2` and `1`. Expected green
     (after implementation): passes with generation 2, zero replay, `rpc.calls == 2`, and one
     acknowledged prefix entry cleared.

4. `generations::cached_register_waits_for_successful_generation` (existing update; failed
   branch only; `xsd_bridge::tests::generations`):
   - Setup: keep the existing two-iteration loop (`for failed_reseed in [false, true]`), the
     existing `GatedRpc::new(vec![2], 1)` for `failed_reseed == true`,
     `GatedRpc::new(vec![1], 0)` for `failed_reseed == false`, `fixture(&rpc)`,
     `retain(&backend, "xsd-cached")`, and the existing `failed_reseed` setup assertions
     (`restart` returns the retryable error, `BridgeState::Degraded(_)`, channel none, stops
     `2`) unchanged. Keep the success branch (`failed_reseed == false`) behavior and assertions
     unchanged: `restart` stays pending at gated call 1, cached register is pending, channel is
     none, recording `(false, true, 1, 1, true)`.
   - Action: keep `let mut cached = Box::pin(backend.register("xsd-cached", &set));` and
     `let observed = poll_once(cached.as_mut()).await; let pending = observed.is_pending();`.
     In the `failed_reseed == true` branch only: assert `pending` is true, await
     `rpc.entered.notified().await;` (gated on-demand register call 2), read `launches =
     launcher.launches.load(Ordering::SeqCst)` and `registrations =
     rpc.calls.load(Ordering::SeqCst)`, then assert the cleared empty reseed already published
     generation 2 before the on-demand register: clone the channel with
     `let published = backend.channel.read().await.clone().expect("cleared empty reseed must
     publish generation 2 before the on-demand register");`, assert
     `published.generation == 2`, and assert
     `matches!(*backend.slot.state_rx.borrow(), BridgeState::Ready { .. })`. Assert
     `launches == 2` and `registrations == 2` (launch/registration counts stay `2/2`). Do not
     assert `channel.is_none()` in this branch: the old unconditional
     `assert!(backend.channel.read().await.is_none())` moves into the `else` (success) branch
     only. Then call `rpc.release.notify_one();`.
   - Assert: in the failed branch skip awaiting `restart` again (already awaited as `Err`);
     `let registered = match observed { Poll::Ready(result) => result, Poll::Pending =>
     cached.await };` resolves `registered.unwrap() == "xsd-cached"` after release;
     `current_acknowledged` is true (published generation `> 1`); `rpc.calls` equals the captured
     `registrations` value; the existing final tuple assertion remains exactly
     `outcomes == [(false, true, 1, 1, true), (true, true, 2, 2, true)]`.
   - Command: `cargo test -p camel-component-validator --lib xsd_bridge::tests::generations::cached_register_waits_for_successful_generation -- --exact --nocapture`
   - Expected red (before implementation): the failed branch observes a gated call 2 while the
     channel is still `None` (the old reseed replays `xsd-cached` and publication waits for that
     acknowledgement), so the published-generation assertion fails. Expected green (after
     implementation): the empty reseed publishes generation 2 first, the on-demand register is
     pending at gated call 2 with `(launches, registrations) == (2, 2)`, and the final outcomes
     tuple is unchanged.

5. `cleared_reseed_registers_on_demand_before_validate` (new;
   `xsd_bridge::tests::generations`):
   - Setup: build `let rpc = Arc::new(MockRpc::new(true).with_ordinal_failure(2)
     .with_state_aware());`. Build
     `let mut backend = XsdBridgeBackend::for_test(rpc.clone(), lazy_channel());` and replace
     `backend.launcher` with
     `Arc::new(CountingLauncher { launches: AtomicUsize::new(0), stops: AtomicUsize::new(0),
     events: Arc::new(StdMutex::new(Vec::new())) })`. Build `let prefix =
     sample_set(b"<xsd:prefix/>");` and a root+child set `let mut main =
     sample_set(b"<xsd:main/>"); main.resources.insert("a/child.xsd".to_string(),
     b"<xsd:child/>".to_vec()); let main_id = main.cache_key();`. Retain both directly in
     `backend.schemas`: insert `"xsd-prefix"` with `Arc::new(prefix)` and `main_id` with
     `Arc::new(main.clone())`.
   - Action: trigger the failed launch with
     `let failed = backend.restart_bridge(1).await.expect_err("retained reseed must fail at
     ordinal call 2");`, assert `XsdBridgeBackend::is_transport_retryable(&failed)`, assert
     `backend.schemas.is_empty()`, assert `rpc.captured.lock().expect("capture lock").len() == 2`
     (partial acknowledgement: call 1 acked, call 2 failed), and assert
     `rpc.registered_ids().len() == 1`. Simulate the replacement process with
     `rpc.simulate_new_process();` and assert `rpc.registered_ids().is_empty()`. Then call
     `let ready = backend.ensure_bridge_ready().await.expect("next generation must publish");`,
     assert `ready.generation == 2`, assert captured length is still `2` (zero replay RPCs),
     and assert `rpc.registered_ids().is_empty()` (new process has no registered ids). Call
     `let validation_err = backend.validate(&main_id, b"<doc/>".to_vec()).await.expect_err(
     "state-aware mock must reject validation before registration");`, assert
     `matches!(validation_err, ValidatorError::Transport { source: Some(_), .. })` (the
     state-aware `not_found` error is non-retryable and surfaced unchanged). Then call
     `assert_eq!(backend.register(&main_id, &main).await.expect("on-demand register must
     succeed"), main_id);`.
   - Assert: inside a scoped block that is dropped before the next await, lock
     `rpc.captured.lock().expect("capture lock")`; assert its length is now `3` (exactly one
     on-demand register RPC), `captured[2]` carries `schema_id == main_id`,
     `root_system_id == "root.xsd"`, `resources.len() == 2`,
     `resources.get("root.xsd").map(Vec::as_slice) == Some(main.root_bytes())`, and
     `resources.get("a/child.xsd").map(Vec::as_slice) ==
     Some(b"<xsd:child/>".as_slice())` (root and child virtual paths together). After that
     scoped block ends, call `backend.validate(&main_id, b"<doc/>".to_vec()).await.expect(
     "validation succeeds after on-demand registration");` and assert
     `launcher.launches.load(Ordering::SeqCst) == 2`.
     Wrap all setup, action, and assertion statements of this test in
     `tokio::time::timeout(Duration::from_secs(2), async {` closed by `})`, then await it and
     call `.expect("failed reseed recovery must finish within deadline")`.
   - Command: `cargo test -p camel-component-validator --lib xsd_bridge::tests::generations::cleared_reseed_registers_on_demand_before_validate -- --exact --nocapture`
   - Expected red (before implementation): fails at `backend.schemas.is_empty()` after the failed
     restart (old behavior retains both sets) and would then replay captured requests on the
     next readiness. Expected green (after implementation): generation 2 publishes with no
     replay RPCs and no registered ids, validation fails until one root+child register RPC, then
     validation succeeds.

6. `failed_launch_preserves_refusal_memo_until_successful_publication` (new;
   `xsd_bridge::tests::refusal_cache`):
   - Setup: use `let schema_id = "xsd-refused-memo";`, `let set =
     sample_set(b"<xsd:refused-memo/>");`, and `let retained =
     sample_set(b"<xsd:retained-memo/>");`. Build the existing fixture
     `let rpc = refusal_rpc(&[(schema_id, refusal_outcome("deterministic refusal")),
     ("xsd-retained-memo", Outcome::TransportUnavailable), (schema_id,
     Outcome::Acknowledged)]);` and `let (backend, launcher) = gated_fixture(&rpc);`. Memoize
     the refusal under generation 1 with the public register call before any failure:
     `let refused = backend.register(schema_id, &set).await.expect_err("deterministic refusal
     must surface");`, assert it is `ValidatorError::CompilationFailed { message, .. }` with
     `message == "deterministic refusal"`, assert `rpc.register_calls.load(Ordering::SeqCst) ==
     1`, and insert the retained set directly with
     `backend.schemas.insert("xsd-retained-memo".to_string(), Arc::new(retained));`.
   - Action: fail a replacement before publication with
     `let failed = backend.restart_bridge(1).await.expect_err("restart reseed must fail before
     publication");` and assert `XsdBridgeBackend::is_transport_retryable(&failed)`. Assert only
     the two setup/failure RPCs ran (`rpc.register_calls.load(Ordering::SeqCst) == 2`), assert
     `backend.schemas.is_empty()`, and inspect the refusal memo by direct map access only:
     `assert_eq!(backend.refusals.len(), 1); match
     backend.refusals.get(&(schema_id.to_string(), 1)) { Some(entry) => match entry.value() {
     ValidatorError::CompilationFailed { message, .. } => assert_eq!(message, "deterministic
     refusal"), other => panic!("expected typed CompilationFailed refusal, got {other:?}") },
     None => panic!("failed launch must preserve refusals[(schema_id, 1)]") };`. Do not call
     public `backend.register` here or at any point before the successful publication. Then
     explicitly publish generation 2 with
     `let ready = backend.ensure_bridge_ready().await.expect("next generation must publish");`,
     assert `ready.generation == 2`, assert `rpc.register_calls.load(Ordering::SeqCst) == 2`
     (the cleared cache means the publication sends zero replay RPCs), and assert
     `backend.refusals.is_empty()` (successful generation publication clears the memo).
   - Assert: only after publication, call
     `assert_eq!(backend.register(schema_id, &set).await.expect("register after publication
     must send one RPC"), schema_id);`, assert
     `rpc.register_calls.load(Ordering::SeqCst) == 3` (exactly one new RPC after publication),
     assert the captured schema-id occurrences for `schema_id` are exactly `2` (the initial
     refusal and the post-publication register, none between), and assert
     `launcher.launches.load(Ordering::SeqCst) == 2`. Wrap all setup, action, and assertion
     statements of this test in `tokio::time::timeout(Duration::from_secs(2), async {` closed by
     `})`, then await it and call `.expect("refusal memo lifecycle must finish within deadline")`.
   - Command: `cargo test -p camel-component-validator --lib xsd_bridge::tests::refusal_cache::failed_launch_preserves_refusal_memo_until_successful_publication -- --exact --nocapture`
   - Expected red (before implementation): fails at `backend.schemas.is_empty()` after the
     failed launch and would also fail the zero-replay `register_calls == 2` assertion because
     the old cache retains and replays `"xsd-retained-memo"`. Expected green (after
     implementation): the refused memo survives the failed launch by direct map inspection,
     generation 2 publishes empty and clears the memo, and the next register sends one RPC.

**Requirement coverage (3 requirements / 16 scenarios):**

| Requirement | Scenario | Owning test(s) |
| --- | --- | --- |
| Failed reseed clears the retained schema cache | Partial reseed failure clears acknowledged prefix and failed set | `reseed_partial_failure_clears_cache_keeps_error_logs_once` |
| Failed reseed clears the retained schema cache | Detached reconnect failure clears without lifecycle actions | `reconnect_reseed_failure_clears_without_lifecycle_or_generation_change` |
| Failed reseed clears the retained schema cache | Launch failure keeps existing state and error effects | `generations::failed_reseed_unpublishes_and_next_call_reseeds` (partial ack then failure; exact error/source/retryability, one scoped ERROR log, configured metric once, `Degraded`, stop, unpublished channel, unchanged generation, zero replay) |
| Failed reseed clears the retained schema cache | Failed launch recovery starts empty and registers on demand | `generations::failed_reseed_unpublishes_and_next_call_reseeds` and `cleared_reseed_registers_on_demand_before_validate` |
| Failed reseed clears the retained schema cache | Successful reseed and refusal memo are unchanged | existing `reseed_completes_all_registrations_before_returning` and `failed_launch_preserves_refusal_memo_until_successful_publication` |
| Schema cache key includes child digests and replay re-registers the set | Changed child yields a new cache key | existing `changed_child_yields_new_cache_key` |
| Schema cache key includes child digests and replay re-registers the set | Restart replay re-registers the whole set | existing `reconnect_reseeds_every_virtual_path` |
| Schema cache key includes child digests and replay re-registers the set | Process death recovery registers the full set on demand | `cleared_reseed_registers_on_demand_before_validate` and zero-replay assertion in `generations::failed_reseed_unpublishes_and_next_call_reseeds` |
| Deterministic bridge refusals are memoized per generation and bounded | First refusal costs one RPC, repeats cost none | existing `refusal_cache::first_refusal_costs_one_rpc_subsequent_cost_none` |
| Deterministic bridge refusals are memoized per generation and bounded | Transient transport failure is not memoized | existing `refusal_cache::transient_transport_error_is_not_cached_and_retries` |
| Deterministic bridge refusals are memoized per generation and bounded | Non-refusal response error is not memoized | existing `refusal_cache::non_refusal_response_error_is_not_memoized` |
| Deterministic bridge refusals are memoized per generation and bounded | Successful generation publication clears the negative cache | existing `refusal_cache::restart_clears_negative_cache_and_retries` |
| Deterministic bridge refusals are memoized per generation and bounded | Failed replacement preserves the negative cache | `failed_launch_preserves_refusal_memo_until_successful_publication` |
| Deterministic bridge refusals are memoized per generation and bounded | Stale-generation refusal is not memoized | existing `refusal_cache::stale_generation_refusal_is_not_memoized` |
| Deterministic bridge refusals are memoized per generation and bounded | Combined cache respects the configured bound | existing `refusal_cache::refusal_insert_full_clears_at_combined_bound` |
| Deterministic bridge refusals are memoized per generation and bounded | Different schema identities do not collide | existing `refusal_cache::different_schema_ids_do_not_collide` |

**Existing tests that must remain unchanged:** all existing tests in
`crates/components/camel-validator/src/xsd_bridge.rs` except the two intentional updates in tests
3 and 4 above, especially `refusal_cache::{first_refusal_costs_one_rpc_subsequent_cost_none,
transient_transport_error_is_not_cached_and_retries, non_refusal_response_error_is_not_memoized,
different_schema_ids_do_not_collide, stale_generation_refusal_is_not_memoized,
restart_clears_negative_cache_and_retries, refusal_insert_full_clears_at_combined_bound,
success_insert_clears_refusals_at_combined_bound, set_max_entries_shrink_clears_refusals}`,
`changed_child_yields_new_cache_key`, `reconnect_reseeds_every_virtual_path`,
`reseed_completes_all_registrations_before_returning`, `reseed_failure_surfaces_as_error`,
`generations::{concurrent_caller_waits_for_restart_reseed,
concurrent_transport_retries_restart_once, stale_generation_restart_reuses_current,
stale_generation_ack_is_reregistered}`, and
`compiled::tests::xsd_bridge_register_error_propagates_on_validate`.

**Acceptance:**
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-validator --all-targets -- -D warnings` exits 0.
- `cargo test -p camel-component-validator --lib` exits 0 with 0 failed; the six test names in
  this block are present and pass, and the prior lib suite remains green (baseline 198 passed).
- `cargo test -p camel-component-validator` (the AGENTS.md local lane command) exits 0, including
  `tests/http_status.rs` and `tests/yaml_dsl_e2e.rs`.
- `cargo xtask lint-unwrap`, `cargo xtask lint-test-sleep`, and `cargo xtask lint-unbounded-wait`
  each exit 0.
- The implementation diff touches only `crates/components/camel-validator/src/xsd_bridge.rs`,
  `crates/components/camel-validator/Cargo.toml`, `crates/components/camel-validator/CONTEXT.md`,
  and narrow `Cargo.lock` metadata limited to the `camel-component-validator` package dependency
  list adding the existing workspace `tracing-test` dev dependency (no other lockfile entry,
  version, checksum, or resolution change; no production dependency, public API, Java bridge,
  wire protocol, or configuration change).

- [x] 1.1
