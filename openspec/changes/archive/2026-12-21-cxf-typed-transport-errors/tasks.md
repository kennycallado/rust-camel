# Tasks: cxf-typed-transport-errors

Single phase (no `## Phase N` groups; design.md has no Phases section). All
tasks touch `crates/components/camel-cxf` and the openspec change dir only.
Conventions: run cargo from the worktree with
`CARGO_TARGET_DIR=/home/shared/tmp/cxf-typed-transport-errors/target`;
`cargo fmt --check --all` must stay clean after every task;
`cargo clippy -p camel-component-cxf --all-targets -- -D warnings` applies
after every task EXCEPT Task 1.1 (classifier has no production caller
until Task 1.2 — see Task 1.1's acceptance note; the clippy gate resumes
at Task 1.2).

## camel-component-cxf: typed transport-error classification

### Task 1.1: Shared typed classifier `is_transport_status` in error.rs

**Files:**
- `crates/components/camel-cxf/src/error.rs` (modified)

**Steps:**
1. Add to `error.rs`, above `CxfError`:
   ```rust
   /// Typed transport evidence for slot recovery. Recovery evidence ONLY —
   /// never replay evidence. Source-less `Internal` is insufficient evidence,
   /// not proof of remote origin, and wire message text is never read.
   /// Remote `Unavailable` and truncation `Unknown` are documented residuals
   /// (change design.md §Safe retry semantics); the health monitor owns
   /// detection of a dead bridge.
   pub(crate) fn is_transport_status(status: &tonic::Status) -> bool {
       match status.code() {
           tonic::Code::Unavailable => true,
           tonic::Code::Internal => {
               std::error::Error::source(status).is_some()
           }
           _ => false,
       }
   }
   ```
2. In the `mod tests` of the same file, add a deterministic `Internal`-with-
   source constructor plus its supporting error type:
   ```rust
   #[derive(Debug)]
   struct StatusAsSource(tonic::Status);
   impl std::fmt::Display for StatusAsSource {
       fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
           write!(f, "wrapped: {}", self.0)
       }
   }
   impl std::error::Error for StatusAsSource {
       fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
           Some(&self.0)
       }
   }
   fn internal_with_source(msg: &str) -> tonic::Status {
       tonic::Status::try_from_error(Box::new(StatusAsSource(
           tonic::Status::internal(msg.to_string()),
       )))
       .expect("wrapped-status construction must classify as Internal")
   }
   ```
3. Add the classifier unit tests listed below (the three legacy
   text-heuristic tests are deleted in Task 1.2 step 1, when the function
   they reference is removed).

**Tests:** (all in `crates/components/camel-cxf/src/error.rs` `mod tests`)
- `is_transport_status_unavailable_is_recovery_evidence`: setup
  `tonic::Status::unavailable("connection dropped")` → call
  `is_transport_status` → assert `true`.
- `is_transport_status_internal_without_source_is_insufficient`: setup
  `tonic::Status::internal("transport channel closed")` (no source) → call
  → assert `false` (legacy heuristic flipped; wire text never read).
- `is_transport_status_internal_with_source_is_recovery_evidence`: setup
  `internal_with_source("h2 protocol error")` → call → assert `true`.
- `is_transport_status_unknown_fallback_with_source_is_not_evidence`: setup
  `tonic::Status::from_error(Box::new(std::io::Error::new(
  std::io::ErrorKind::BrokenPipe, "broken pipe")))` → assert `false`
  (Unknown truncation signal intentionally triggers no recovery).
- `is_transport_status_other_codes_are_not_evidence`: setup
  `deadline_exceeded`, `cancelled`, `invalid_argument` statuses → assert
  all `false`.

**Acceptance:**
- `cargo test -p camel-component-cxf --lib` passes (204 baseline + 5 new
  = 209).
- `grep -c 'message().to_lowercase' crates/components/camel-cxf/src/error.rs`
  exits with status 1 (no match — expected).
- NOTE: `cargo clippy -p camel-component-cxf --all-targets -- -D warnings`
  is NOT a Task 1.1 gate — the classifier has no production caller until
  Task 1.2, so `dead_code` would fail `-D warnings`. The clippy gate
  applies from Task 1.2 onward (its acceptance runs it).

- [x] 1.1

### Task 1.2: Producer recovery seam (`RecoveryRequest`, executor, recorder, typed error shape)

**Files:**
- `crates/components/camel-cxf/src/producer.rs` (modified)

**Steps:**
1. Delete `fn is_transport_error` (:34-46) AND the three legacy text-
   heuristic tests that reference it in `mod tests`:
   `is_transport_error_detects_unavailable` (:618),
   `is_transport_error_detects_internal_transport_text` (:624),
   `is_transport_error_ignores_non_transport_internal` (:630). Import
   `crate::error::is_transport_status` for the arm rewrite (step 5).
2. Add the seam types and functions (all `pub(crate)` or private, no public
   API surface):
   ```rust
   /// Slot-recovery request computed from typed evidence. Recovery is
   /// bookkeeping for FUTURE explicit sends only; it is never replay.
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub(crate) enum RecoveryRequest { None, RefreshSlot, RestartSlot }

   /// Pure decision: non-qualifying failure → no request; qualifying
   /// failure with no prior outcome → exactly one refresh; restart only
   /// when that refresh fails.
   fn recovery_request(
       is_recovery_evidence: bool,
       refresh_outcome: Option<&Result<(), crate::error::CxfError>>,
   ) -> RecoveryRequest {
       match (is_recovery_evidence, refresh_outcome) {
           (false, _) => RecoveryRequest::None,
           (true, None) => RecoveryRequest::RefreshSlot,
           (true, Some(Ok(()))) => RecoveryRequest::None,
           (true, Some(Err(_))) => RecoveryRequest::RestartSlot,
       }
   }

   /// Execute a recovery request against the pool. RefreshSlot →
   /// `refresh_slot_channel`; RestartSlot → `restart_slot` (escalation).
   async fn apply_recovery(
       pool: &crate::pool::CxfBridgePool,
       key: &str,
       request: RecoveryRequest,
   ) -> Result<(), crate::error::CxfError> {
       match request {
           RecoveryRequest::None => Ok(()),
           RecoveryRequest::RefreshSlot => pool.refresh_slot_channel(key).await,
           RecoveryRequest::RestartSlot => {
               pool.restart_slot(key);
               Ok(())
           }
       }
   }
   ```
3. Build the typed transport error through the `OpaqueErrorSource` wrapper
   (probed chain: hop 1 outer `Arc<OpaqueErrorSource>` node, hop 2
   `CxfError::Transport` downcast, hop 3 the original `tonic::Status` as
   its direct source; endpoint redacted). Add to producer.rs:
   ```rust
   fn transport_failure_error(
       status: tonic::Status,
       endpoint: &str,
       refresh_failure: Option<&crate::error::CxfError>,
   ) -> CamelError {
       let mut message = format!("CXF gRPC invoke transport error: {status}");
       if let Some(e) = refresh_failure {
           message.push_str(&format!("; refresh failed: {e}"));
       }
       CamelError::ProcessorErrorWithSource(
           message,
           Arc::new(camel_api::OpaqueErrorSource::new(Arc::new(
               CxfError::Transport {
                   message: "CXF gRPC invoke transport error".to_string(),
                   endpoint: redact_url(endpoint),
                   source: Some(status),
               },
           ))),
       )
   }
   ```
   (`camel_api::OpaqueErrorSource` is exported from
   `camel-api/src/error.rs:230`; `new` takes
   `Arc<dyn std::error::Error + Send + Sync>`.)
4. Add the crate-private recorder field and accessors. Field on
   `CxfProducer`:
   `recovery_recorder: Option<Arc<tokio::sync::Mutex<Vec<RecoveryRequest>>>>`.
   `new()` sets `None` (production constructors stay recorder-free — ruling
   5c). `from_channel` (existing `#[cfg(any(test, feature = "test-util"))]`
   harness) sets `Some(Arc::new(Mutex::new(Vec::new())))`. Extend the
   manual `Clone` impl (producer.rs:73-89) to `Arc::clone` the new field.
   In `call()`, capture an owned recorder handle alongside the other
   clones (`let recorder = self.recovery_recorder.clone();`) BEFORE
   `Box::pin(async move` (producer.rs:250-265) — the async block must not
   borrow `self`. Recording
   happens on the invoke path BEFORE the request executes (step 5). Test
   accessor, gated and type-erased so `RecoveryRequest` never appears in a
   public signature. Recording inside the async arm uses the async lock on
   the OWNED handle captured before `Box::pin` (step 5) — the future must
   not touch `&self`; the accessor below reads via `try_lock` with an
   empty-vec fallback —
   deterministic in tests because they read the log only after the call
   future has completed, when the mutex is free:
   ```rust
   #[cfg(any(test, feature = "test-util"))]
   pub fn recovery_request_log(&self) -> Vec<&'static str> {
       match &self.recovery_recorder {
           None => Vec::new(),
           Some(rec) => match rec.try_lock() {
               Ok(guard) => guard
                   .iter()
                   .map(|r| match r {
                       RecoveryRequest::None => "none",
                       RecoveryRequest::RefreshSlot => "refresh_slot",
                       RecoveryRequest::RestartSlot => "restart_slot",
                   })
                   .collect(),
               Err(_) => Vec::new(),
           },
       }
   }
   ```
5. Rewrite the invoke error arms (:347-370). RETAIN the existing
   slot-key binding `let key = CxfBridgePool::slot_key();` (:354) — only
   the arm bodies change. The transport arm
   `Err(status) if is_transport_status(&status)` executes the request
   RETURNED by the pure decision (never a hard-coded variant), recording
   each computed request BEFORE executing it:
   ```rust
   // transport arm, inside the async block; `recorder` is the owned
   // handle captured before Box::pin
   let first = recovery_request(true, None); // RefreshSlot
   if let Some(rec) = recorder.as_ref() {
       rec.lock().await.push(first);
   }
   let refresh_result = apply_recovery(&pool, &key, first).await;
   let second = recovery_request(true, Some(&refresh_result));
   let mut refresh_failure = None;
   if second != RecoveryRequest::None {
       if let Some(rec) = recorder.as_ref() {
           rec.lock().await.push(second);
       }
       let _ = apply_recovery(&pool, &key, second).await;
       refresh_failure = match &refresh_result {
           Err(e) => Some(e),
           Ok(()) => None,
       };
   }
   return Err(transport_failure_error(
       status,
       &endpoint_addr,
       refresh_failure,
   ));
   ```
   (Borrow the refresh result — `Some(&refresh_result)` matched by
   reference; do NOT build `Some(&Err(refresh_err))`, which would move
   the error before it is surfaced.) The
   non-transport arm keeps the existing plain
   `CamelError::ProcessorError(format!("CXF gRPC invoke error: {status}"))`
   and structurally never touches recovery. Every failed send still returns
   exactly one error with no replay (single `client.invoke(request).await`,
   no retry construct).
6. Add the in-crate unit tests listed below to `mod tests` in producer.rs
   (child module: full field access allowed).

**Tests:** (all in `crates/components/camel-cxf/src/producer.rs` `mod tests`)
- `recovery_request_no_request_for_non_qualifying`:
  `recovery_request(false, None)` and `recovery_request(false, Some(&Ok(())))`
  → both `RecoveryRequest::None` (zero recovery requests).
- `recovery_request_exactly_one_refresh_for_qualifying`:
  `recovery_request(true, None)` → `RefreshSlot`;
  `recovery_request(true, Some(&Ok(())))` → `None` (one refresh, then stop).
- `recovery_request_restart_only_on_refresh_failure`:
  `recovery_request(true, Some(&Err(CxfError::Bridge { message: "no slot".into(), slot_key: "cxf".into(), source: None })))`
  → `RestartSlot`.
- `apply_recovery_restart_request_makes_slot_restarting`: setup pool from
  `test_pool()` config with an inserted `Ready` slot (pattern of
  `producer_with_bridge_state`); act `apply_recovery(&pool, &key, RestartSlot)`
  → assert slot `state_rx` now holds `BridgeState::Restarting { attempt: 0, .. }`.
- `apply_recovery_refresh_without_process_is_ok_and_leaves_state`: setup
  `Ready` slot with `process: None`; act `apply_recovery(RefreshSlot)` →
  assert `Ok(())` and `state_rx` still `Ready` (unchanged borrow).
- `apply_recovery_refresh_missing_slot_is_err`: pool without the key →
  assert `Err` whose message contains `"no slot for key"`.
- `transport_failure_error_chain_reaches_typed_transport_then_status`:
  act `transport_failure_error(tonic::Status::unavailable("connection dropped"),
  "http://admin:s3cret@soap.example.com:9000/OrderService", None)` →
  assert the result matches `CamelError::ProcessorErrorWithSource(..)`;
  `std::error::Error::source(&err)` hop 1 is the outer Arc node;
  `.source()` of that node downcasts to `CxfError` and matches
  `CxfError::Transport { .. }` whose `endpoint` equals
  `"http://***@soap.example.com:9000/OrderService"` (redacted); that
  node's direct source downcasts to `tonic::Status` with code
  `Unavailable`; the outer message contains `"transport error"` and does
  NOT contain `s3cret`.
  (The dead-endpoint invoke test is intentionally NOT duplicated here —
  Task 1.3's counting-connector test covers the client-side connect
  failure with an exact attempt assertion; plan-bless round 1 finding 4.)

Negative-check note (mutation pin, ruling 5c): the execution-vs-recording
distinction is pinned by CONCRETE negative checks at the executor level:
replacing the `RestartSlot` arm of `apply_recovery` with a bare `Ok(())`
turns `apply_recovery_restart_request_makes_slot_restarting` red (no
`Restarting` state transition), and replacing the `RefreshSlot` arm with
`Ok(())` turns `apply_recovery_refresh_missing_slot_is_err` red (no
`no slot for key` error). The decision inputs are pinned by the
`recovery_request_*` tests. What in-crate tests CANNOT prove: the arm→
executor call on the live invoke path (refresh with `process: None` has no
observable effect, and the refresh-failure branch is unreachable in-crate
— `get_or_create_slot` re-creates a missing slot; `process.connect()`
needs a live bridge). The live refresh-then-restart sequence is therefore UNVERIFIED by any automated suite today — accepted unverified surface, recorded in design.md.

**Acceptance:**
- `cargo test -p camel-component-cxf --lib` passes; expected lib count
  after this task: 204 + 5 (Task 1.1) − 3 (legacy text-heuristic tests
  deleted in step 1) + 7 new = **213**.
- `grep -rn 'is_transport_error' crates/components/camel-cxf/src/` exits 1
  (no match — expected; both the fn and the three legacy tests gone).
- `grep -rn 'RecoveryRequest' crates/components/camel-cxf/src/*.rs` shows
  only `producer.rs` hits (no public-API leakage; the only public fn is the
  `&'static str`-returning test accessor).
- `cargo clippy -p camel-component-cxf --all-targets -- -D warnings` and
  `cargo fmt --check --all` exit 0.

- [x] 1.2

### Task 1.3: Producer invoke-path mock tests (receipts, downstream text, counting connector)

**Files:**
- `crates/components/camel-cxf/tests/producer_unit_test.rs` (modified)
- `crates/components/camel-cxf/Cargo.toml` (modified)
- `Cargo.lock` (modified — the dev-dependency change rewrites the
  camel-component-cxf dependency stanza; CI runs `cargo check --workspace
  --locked`, so the lock must be committed with the change)

**Steps:**
1. Add to `[dev-dependencies]` in `Cargo.toml`:
   `hyper-util = { workspace = true, features = ["tokio"] }` (workspace pin
   exists at root `Cargo.toml:253`, `default-features = false`; the `tokio`
   feature provides `TokioIo`). tonic 0.14.9 bounds
   `connect_with_connector_lazy` with `C::Response: hyper::rt::Read +
   hyper::rt::Write + Send + Unpin` (endpoint.rs:683-688) and hyper 1.13.1
   ships no tokio impls — only `hyper_util::rt::TokioIo` implements them
   (hyper-util-0.1.21 src/rt/tokio.rs:162). The connector's `Uri` type is
   `tonic::transport::Uri` (tonic re-exports `hyper::Uri` at
   transport/mod.rs:135) — no `http` dev-dependency is added.
2. Replace the legacy pair
   `cxf_transport_failure_never_replays_invocation` /
   `cxf_later_explicit_send_recovers_after_transport_failure` internals:
   the `Internal("transport channel closed")` leg moves to the
   not-recovery set (it has no source chain); keep the Unavailable leg and
   the later-explicit-send recovery proof unchanged in behavior.
3. Add the mock-receipt tests (below) using `ScriptedInvokeOutcome` +
   `invocation_count` (counts receipts before responding) and the recorder
   accessor from Task 1.2.
4. Add the counting-connector client-side fixture — implement exactly:
   ```rust
   #[derive(Clone)]
   struct CountingRefusedConnector(Arc<std::sync::atomic::AtomicUsize>);
   impl tower::Service<tonic::transport::Uri> for CountingRefusedConnector {
       // Response is never constructed: call() always fails. TokioIo is
       // the hyper-util adapter that implements hyper::rt::Read/Write.
       type Response = hyper_util::rt::TokioIo<tokio::net::TcpStream>;
       type Error = std::io::Error;
       type Future = std::pin::Pin<
           Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
       >;
       fn poll_ready(
           &mut self,
           _cx: &mut std::task::Context<'_>,
       ) -> std::task::Poll<Result<(), Self::Error>> {
           std::task::Poll::Ready(Ok(()))
       }
       fn call(&mut self, _uri: tonic::transport::Uri) -> Self::Future {
           self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
           Box::pin(std::future::ready(Err(std::io::Error::new(
               std::io::ErrorKind::ConnectionRefused,
               "refused by test connector",
           ))))
       }
   }
   ```
   Build the channel with
   `Endpoint::from_shared("http://127.0.0.1:1")?.connect_with_connector_lazy(CountingRefusedConnector(counter))`
   and feed it to `CxfProducer::from_channel`. (`tokio::net` is available
   in tests via the existing tokio dev-dependency's `net` feature;
   `io::Error: Into<tonic::BoxError>` holds.)
5. Update the legacy tests and add the new tests listed below. Every new
   `ready_call` await and mock-state lock acquisition is bounded with
   `tokio::time::timeout(STATE_LOCK_BUDGET, ..)` (the existing 5s constant
   and pattern in this file, e.g. `timeout_ms_zero_uses_default`) — "no
   sleeps" means no `tokio::time::sleep` synchronization (lint-test-sleep),
   not unbounded awaits.

**Tests:** (all in `crates/components/camel-cxf/tests/producer_unit_test.rs`)
- `cxf_unavailable_is_recovery_evidence_and_not_replayed`: setup mock
  bridge, scripted outcomes `[Error(unavailable("connection dropped")),
  Success(b"unused-success")]`; act one `ready_call` → assert: error is
  `CamelError::ProcessorErrorWithSource` whose message contains
  `"CXF gRPC invoke transport error"`; `invocation_count` == `1`; queued
  success still present (`scripted_outcomes.len()` == `1`); producer
  `recovery_request_log()` == `["refresh_slot"]`.
- `cxf_internal_text_without_source_is_not_recovery_evidence`: scripted
  `[Error(internal("transport channel closed")), Success(..)]` → assert:
  error is plain `CamelError::ProcessorError` (NOT
  `ProcessorErrorWithSource`) containing `"CXF gRPC invoke error"`;
  `invocation_count` == `1`; queued success unconsumed;
  `recovery_request_log()` is empty.
- `cxf_downstream_connect_internal_text_is_not_recovery`: scripted
  `[Error(internal("java.net.ConnectException: Connection refused")),
  Success(b"unused")]` → same assertions as above (receipt 1, plain shape,
  empty log, unconsumed success) — mirrors `CxfBridgeService.java:286-312`.
- `cxf_downstream_tls_internal_text_is_not_recovery`: scripted
  `[Error(internal("javax.net.ssl.SSLHandshakeException: handshake failed")),
  Success(b"unused")]` → same assertions (bd AC explicit TLS leg).
- `cxf_deadline_exceeded_never_replays`: scripted
  `[Error(deadline_exceeded("too slow")), Success(b"unused")]` → assert
  `invocation_count` == `1`, queued success unconsumed, plain error shape,
  empty log.
- `cxf_client_side_connect_failure_is_exactly_one_attempt_with_typed_shape`:
  setup producer over the counting-connector channel (Task 1.2 recorder
  installed by `from_channel`); act one `ready_call` → assert: connector
  counter == `1` (exact attempt assertion, no TCP accept counts, no free
  ports); error matches `ProcessorErrorWithSource` with message containing
  `"CXF gRPC invoke transport error"`; source chain reaches
  `CxfError::Transport` (hop 2 downcast) whose direct source is a
  `tonic::Status` (hop 3); endpoint in the Transport node is redacted
  (build `from_channel` with address
  `"http://admin:s3cret@soap.example.com:9000/OrderService"` and assert the
  node's endpoint == `"http://***@soap.example.com:9000/OrderService"` and
  the outer message does not contain `s3cret`); `recovery_request_log()`
  == `["refresh_slot"]`.
- `cxf_later_explicit_send_recovers_after_transport_failure` (kept):
  unchanged assertions — still passes because refresh with `process: None`
  leaves the slot `Ready` on the same channel.

**Acceptance:**
- `cargo test -p camel-component-cxf --test producer_unit_test` passes;
  recorded count delta: removed 1 (`cxf_transport_failure_never_replays_invocation`
  restructured into 2), added 6 → 22 − 1 + 6 = **27**.
- `grep -n 'connect_with_connector_lazy\|AtomicUsize\|TokioIo' tests/producer_unit_test.rs`
  hits present (counting connector in use); no NEW `TcpListener` usage in
  the added tests (no free-port tricks; `spawn_mock_bridge`'s internal
  bind on port 0 is pre-existing infrastructure, untouched).
- `cargo test -p camel-component-cxf` full crate green (Task 1.5 records
  final counts).

- [x] 1.3

### Task 1.4: Consumer alignment to the typed classifier

**Files:**
- `crates/components/camel-cxf/src/consumer.rs` (modified)
- `crates/components/camel-cxf/src/consumer/tests.rs` (modified)
- `crates/components/camel-cxf/tests/consumer_profile_test.rs` (modified)

**Steps:**
1. Delete `fn is_bridge_transport_error` (:188-191) and its text test
   `is_bridge_transport_error_detects_transport` in
   `src/consumer/tests.rs`.
2. Add the pure counter decision (threshold 2, the existing constant):
   ```rust
   /// One counter-input event for the consumer stream loop.
   #[derive(Debug, Clone, Copy)]
   pub(crate) enum StreamEvent {
       Opened,
       Failed { recovery_evidence: bool },
   }
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub(crate) enum CounterAction {
       Reset,
       Advance(u32),
       TriggerRefresh,
   }
   /// Pure: success resets; non-qualifying failure resets (text never
   /// advances the counter); qualifying failures advance and trigger the
   /// channel refresh at the 2nd consecutive failure.
   fn counter_action(event: StreamEvent, consecutive: u32) -> CounterAction {
       const TRANSPORT_REFRESH_THRESHOLD: u32 = 2;
       match event {
           StreamEvent::Opened => CounterAction::Reset,
           StreamEvent::Failed { recovery_evidence: false } => CounterAction::Reset,
           StreamEvent::Failed { recovery_evidence: true } => {
               let next = consecutive + 1;
               if next >= TRANSPORT_REFRESH_THRESHOLD {
                   CounterAction::TriggerRefresh
               } else {
                   CounterAction::Advance(next)
               }
           }
       }
   }
   ```
3. Rewire the three call sites in the consumer task loop: the
   `open_consumer_stream` success arm sets
   `consecutive_transport_failures` via `counter_action(StreamEvent::Opened, ..)`
   (= 0); the open-error arm (:337-374) evaluates
   `counter_action(StreamEvent::Failed { recovery_evidence:
   is_transport_status(&e) }, consecutive_transport_failures)` — `Reset` →
   counter = 0, `Advance(n)` → counter = n, `TriggerRefresh` → run the
   existing refresh/restart block (unchanged) and counter = 0; the
   stream-read error arm (:478-499) does the same with its `e`. DELETE the
   now-unused `let err = CamelError::ProcessorError(format!("CXF gRPC
   stream error: {e}"))` bindings at BOTH arms (they existed only to feed
   the text matcher; the logs use `%e` directly) — leaving them trips
   clippy `-D warnings` on unused variables. Import
   `crate::error::is_transport_status`. Keep `INVALID_ARGUMENT` early
   return unchanged, keep all `warn!` logging, keep the reconnect loop.
4. Add the pure counter tests in `src/consumer/tests.rs` (below) and the
   open-path mock test in `tests/consumer_profile_test.rs` (below); leave
   `invalid_argument_on_open_is_terminal` (tests/consumer_profile_test.rs:143)
   untouched as the terminal-rejection regression.

**Tests:**
- `counter_action_success_resets` (`src/consumer/tests.rs`):
  `counter_action(StreamEvent::Opened, 1)` → `CounterAction::Reset`.
- `counter_action_non_qualifying_failure_resets` (`src/consumer/tests.rs`):
  `counter_action(StreamEvent::Failed { recovery_evidence: false }, 1)` →
  `CounterAction::Reset` (an `Internal` with transport-y text and no
  source resets, never advances).
- `counter_action_first_qualifying_failure_advances` (`src/consumer/tests.rs`):
  `counter_action(StreamEvent::Failed { recovery_evidence: true }, 0)` →
  `CounterAction::Advance(1)`.
- `counter_action_second_qualifying_failure_triggers_refresh`
  (`src/consumer/tests.rs`): `counter_action(StreamEvent::Failed {
  recovery_evidence: true }, 1)` → `CounterAction::TriggerRefresh`.
- `cxf_consumer_reopens_after_two_unavailable_opens`
  (`tests/consumer_profile_test.rs`): setup consumer against
  `spawn_mock_bridge` with `open_stream_rejections` =
  `[tonic::Code::Unavailable, tonic::Code::Unavailable]` (the mock's
  queue holds `tonic::Code`, not `Status`) — NOTE the mock records each
  open BEFORE returning its queued rejection (mock_bridge.rs:176-180), so
  two rejected opens already put the recorded count at 2; act: start the
  consumer and wait within the existing bounded budget → assert
  `wait_for_open_count(state, 3, budget)` returns 3 opens (the third is
  the ACCEPTED stream after two rejections + counter refresh + reconnect);
  then prove the third stream is LIVE: wait for the sender with the
  bounded `wait_for_consumer_request_sender` pattern (replicate the
  helper from consumer_emission_test.rs:121 — the mock publishes
  `consumer_requests_tx` AFTER recording the open, so open count alone
  does not imply sender availability), REGISTER
  `state.expect_response_completion("liveness-1")` BEFORE sending, then
  send one `ConsumerRequest` and await the completion receiver within the
  bounded budget (the route replies through the file's existing
  `reply_ok` fixture at consumer_profile_test.rs:384).
- `cxf_consumer_stream_read_error_reconnects`
  (`tests/consumer_profile_test.rs`): setup consumer against
  `spawn_mock_bridge` with NO rejections; act: wait for the first open,
  send `Err(tonic::Status::unavailable("stream reset"))` through the mock's
  `consumer_requests_tx` (here the channel element is
  `Result<ConsumerRequest, Status>` — an injected read error into the
  consumer's `stream.message()` path), wait within the bounded budget →
  assert `wait_for_open_count(state, 2, budget)` returns 2 (the consumer
  left the broken stream and reconnected) — exercises the stream-read
  error arm (:478-499) through the typed classifier.

**Acceptance:**
- `grep -rn 'is_bridge_transport_error' crates/components/camel-cxf/`
  exits 1 (no match — expected).
- `cargo test -p camel-component-cxf --lib` passes; expected lib count
  after this task: 213 + 4 counter tests − 1 deleted `is_bridge` test =
  **216** (final).
- `cargo test -p camel-component-cxf --test consumer_profile_test` passes;
  expected count 8 + 2 = **10**.
- `cargo test -p camel-component-cxf --test consumer_profile_test
  invalid_argument_on_open_is_terminal` exits 0 (regression retained).
- `cargo clippy -p camel-component-cxf --all-targets -- -D warnings` and
  `cargo fmt --check --all` exit 0.

- [x] 1.4

### Task 1.5: Crate verification sweep with recorded counts

**Files:**
- `openspec/changes/cxf-typed-transport-errors/.review-notes.md` (new)

**Steps:**
1. Run from the worktree (env: `CARGO_TARGET_DIR=/home/shared/tmp/
   cxf-typed-transport-errors/target`):
   `cargo test -p camel-component-cxf --lib`,
   `cargo test -p camel-component-cxf`,
   `cargo check -p camel-component-cxf --locked` (dev-dep additions must
   leave the committed `Cargo.lock` reproducible — CI runs
   `cargo check --workspace --locked`),
   `cargo clippy -p camel-component-cxf --all-targets -- -D warnings`,
   `cargo fmt --check --all`,
   `cargo xtask lint-unwrap`.
2. Verify the text-heuristic ban:
   `grep -rn 'to_lowercase()\|message().contains' crates/components/camel-cxf/src/producer.rs
   crates/components/camel-cxf/src/consumer.rs` must EXIT 1 (no match —
   the expected no-match result; grep exit status 1 = zero matches).
3. Write `.review-notes.md` with: baseline counts (lib 204; integration
   3/8/5/8/3/11/8/22/2) vs final counts per suite (expected: lib 216;
   producer_unit_test 27; consumer_profile_test 10; others unchanged),
   the exact commands and exit codes, and the integration-verification
   note (no Docker/JDK ran; CI owns the `docker` lane rows for
   camel-component-cxf; the live invoke-path refresh-then-restart
   sequence is UNVERIFIED by any automated suite today — recorded as
   accepted unverified surface).

**Tests:**
- No new test functions in this task; the recorded evidence IS the test:
  every cargo command above must exit 0, the two greps must exit 1
  (no match), and the counts land in `.review-notes.md`.

**Acceptance:**
- `.review-notes.md` exists with per-suite counts and all exit codes
  (cargo commands 0, greps 1-as-expected).
- `grep -rn 'to_lowercase()' crates/components/camel-cxf/src/producer.rs
  crates/components/camel-cxf/src/consumer.rs` exits 1 (no match —
  expected).

- [x] 1.5
