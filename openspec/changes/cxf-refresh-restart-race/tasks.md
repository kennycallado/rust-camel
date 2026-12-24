# Tasks: cxf-refresh-restart-race

Single phase (design.md `## Phases`). Product fix in `crates/components/camel-cxf`;
e2e verification uses the pre-built native bridge and the existing `cxf_test`
suite, plus one evidence-gated harness probe in the listener test (see Task
1.2 — justified by OBSERVED probe evidence, assertions preserved). Test env
for every command:
`TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target`
and, for e2e,
`CAMEL_CXF_BRIDGE_BINARY_PATH=/home/shared/rust-camel-worktrees/cxf-refresh-restart-race/bridges/cxf/build/native/cxf-bridge`
(bridge already built: 96.3 MB, sha256 `83ec08e9…`; the product fix does not
touch the bridge itself, so no rebuild).

## camel-component-cxf pool recovery

### Task 1.1: Pool recovery ownership — state-first refresh with atomic writes

**Files:**
- `crates/components/camel-cxf/src/pool.rs` (modified)

**Steps:**
1. In `pool.rs`, add a private failure carrier next to `refresh_slot_channel`:
   `struct RefreshConnectFailure { message: String, endpoint: String }` — the
   injected connect step yields `Result<tonic::transport::Channel, RefreshConnectFailure>`.
2. Add a private async helper `CxfBridgePool::finalize_refresh(slot: &Arc<BridgeSlot>, connector: impl Future<Output = Result<Channel, RefreshConnectFailure>> + Send) -> Result<(), CxfError>` — the helper is the SINGLE entry-gate authority:
   - ENTRY GATE (first action, before awaiting the connector): read the state
     via `slot.state_rx.borrow().clone()` (NEVER hold the `borrow()` guard
     across the connector await — tokio `watch` shares one internal lock
     between `Receiver::borrow()` and `Sender::send_if_modified`, so a held
     read guard deadlocks the task's own write; the monitor does the same
     clone at pool.rs:572): `Restarting`/`Degraded`/`Starting`/`Stopped` →
     return `Ok(())` immediately (no connect attempt, no send);
   - on `Ok(channel)`: `slot.state_tx.send_if_modified(|state| if matches!(state, BridgeState::Ready { .. }) { *state = BridgeState::Ready { channel: channel.clone() }; true } else { false })`, then return `Ok(())`;
   - on `Err(failure)`: first `tracing::warn!(message = %failure.message, endpoint = %camel_api::redact::redact_url(&failure.endpoint), "CXF refresh connect failed")` — NEUTRAL wording: the message must not claim a demotion happened (the atomic gate below may delegate to the monitor instead) — and the endpoint is wrapped in the crate's redaction helper (ADR-0076 / lint-log-redaction); then `slot.state_tx.send_if_modified(|state| if matches!(state, BridgeState::Ready { .. }) { *state = BridgeState::Restarting { attempt: 0, next_at: Instant::now() }; true } else { false })`, then return `Ok(())` — success on every recovery-handled path (no caller escalation). Each outcome path performs EXACTLY ONE `send_if_modified` write (single-atomic-write property; watch coalescing makes intermediate writes unobservable, so tests assert observable changes and the implementation review asserts the one-write property).
3. Rewrite `refresh_slot_channel` to (derivation preconditions ONLY — the
   state gate lives in `finalize_refresh`):
   - keep the existing `Err` for a missing slot (unchanged first lines);
   - take `slot.process.lock().await` and hold the guard across the whole decision;
   - `guard.as_ref() == None` → return `Ok(())` (connector not derivable —
     the spec's "process currently taken" clause; a derivation precondition,
     not the state gate);
   - `Some(process)` → derive the connector under the lock: `let endpoint = format!("grpc://127.0.0.1:{}", process.grpc_port());` and a future that awaits `process.connect()`, mapping `BridgeError` → `RefreshConnectFailure { message: e.to_string(), endpoint }`; await `CxfBridgePool::finalize_refresh(&slot, connector).await`.
4. Leave `restart_slot` byte-identical (frozen executor semantics; unreachable
   from this path because refresh no longer returns `Err` for dead processes).
5. Add the seven unit tests below to the existing `#[cfg(test)] mod tests`
   (they use `insert_slot_for_test`, `BridgeSlot::new_ready_for_test`,
   `tonic::transport::Endpoint` lazy channels — the module already imports
   both; a lazy channel: `Endpoint::from_shared("http://127.0.0.1:1").unwrap().connect_lazy()`).
   The injected connector in every scripted test is a future over an
   `Arc<AtomicUsize>` invocation counter plus a scripted outcome, so tests
   can assert both invocation and watch transitions. To publish `Degraded`
   mid-connect (test 6), the connector future sends on `slot.state_tx`
   before resolving (clone the Arc<BridgeSlot> into the future).
   NOTATION for watch assertions (per test): `let mut rx = slot.state_rx.clone();`
   then `rx.borrow_and_update();` to mark the pre-call state seen (drop the
   borrow guard immediately), and after the call assert
   `assert!(matches!(rx.has_changed(), Ok(false)))` /
   `assert!(matches!(rx.has_changed(), Ok(true)))` — tokio 1.54's
   `watch::error::RecvError` has no `PartialEq`, so `assert_eq!` with
   `Ok(..)` does not compile.
   ENTRY POINTS (from plan review): the entry-gate tests (1, 2) and all
   scripted-finalization tests (4, 5, 6) call
   `CxfBridgePool::finalize_refresh(&slot, connector)` DIRECTLY —
   `refresh_slot_channel` derives its connector from `guard.as_ref()`, which
   is always `None` for test slots (no fabricable `BridgeProcess`), so
   routing them through it would make them vacuous or unreachable. Only
   test 3 goes through `refresh_slot_channel` (the process-`None` delegation
   shape). Test 7 uses `pool.restart_slot`.
   - `refresh_delegates_when_monitor_owns_restart` [calls
     `finalize_refresh` directly]: slot state
     `Restarting { attempt: 7, next_at: Instant::now() }`, connector PRESENT
     and scripted to panic/fail the test if its body runs → mark seen via
     `rx.borrow_and_update()`, await the call; assert `Ok(())`, invocation
     counter == 0, `assert!(matches!(rx.has_changed(), Ok(false)))` (no send
     at all), and the final state clone still matches `Restarting{7}` (no
     attempt reset). Entry-gate proof with a present connector (a taken
     process cannot mask a broken gate).
   - `refresh_delegates_when_degraded_or_stopped_or_starting` [calls
     `finalize_refresh` directly]: for each of
     `Degraded("x".into())`, `Stopped`, `Starting` with the same
     panic-if-invoked connector and the same `borrow_and_update()` /
     `matches!(rx.has_changed(), Ok(false))` marking → `Ok(())`, counter
     == 0, state unchanged.
   - `refresh_on_ready_without_connector_returns_ok` [calls
     `refresh_slot_channel`]: slot from `new_ready_for_test` (state
     `Ready{lazy channel}`, process `None`) → `Ok(())`,
     `assert!(matches!(rx.has_changed(), Ok(false)))` (no notification),
     state unchanged.
   - `ready_plus_connect_failure_demotes_exactly_once` [calls
     `finalize_refresh` directly]: state `Ready{lazy channel}`, connector
     scripted `Err(RefreshConnectFailure{..})` → `Ok(())`, counter == 1,
     state is `Restarting{attempt: 0}` (clone-compare via `matches!` —
     `BridgeState` derives `Debug, Clone` only, no `PartialEq`).
   - `delayed_stale_recovery_against_live_replacement` [calls
     `finalize_refresh` directly; TWO sub-cases, deterministic
     delayed-refresh-vs-replacement assertion]:
     (a) connector scripted `Ok(new lazy channel)` → `Ok(())`, counter == 1,
     `assert!(matches!(rx.has_changed(), Ok(true)))` (publication write
     fired), final state clone matches `BridgeState::Ready { .. }` and
     NEVER `Restarting`;
     (b) connector scripted `Err` (a NEW failed connect against the
     replacement is a new dead generation — legal demotion per the delta)
     → `Ok(())`, counter == 1, state is `Restarting{attempt: 0}`.
   - `monitor_wins_during_connect_suppresses_writes` [calls
     `finalize_refresh` directly; two sub-cases in one test]: state
     `Ready{lazy channel}`; share ONE receiver between the test and the
     connector: `let shared_rx = Arc::new(std::sync::Mutex::new(slot.state_rx.clone()));`
     — the connector future moves a clone of that Arc, publishes
     `Degraded("health".into())` on the slot via `state_tx.send` BEFORE
     resolving, then locks the shared receiver and calls
     `borrow_and_update()` (marks the Degraded seen INSIDE the connector).
     Run once with outcome `Ok(channel)`, once with `Err`: both assert
     `Ok(())`, counter == 1 per run, final state clone still matches
     `Degraded(_)`, and — WITHOUT marking seen again after the helper
     returns (a second mark would mask an unwanted refresh write) — locking
     the shared receiver after the call yields
     `assert!(matches!(rx.has_changed(), Ok(false)))`: refresh wrote
     nothing further on either outcome (no publication overwrite on Ok, no
     demotion on Err).
   - `restart_slot_from_ready_demotes_once`: state `Ready{lazy channel}` →
     call `pool.restart_slot(key)`; assert state is `Restarting{attempt: 0}`
     (executor semantics unchanged).

**Tests:** (the seven `#[cfg(test)]` fns above)
- command: `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target cargo test -p camel-component-cxf --lib pool::`
- fail-first: before implementation the tests do not compile
  (`finalize_refresh` absent) — that is the fail-first signal; once the
  helper exists but the gate is missing, tests 1-2 FAIL behaviorally (the
  panic-on-poll connector fires because the naive helper awaits it), so the
  suite discriminates the gate itself, not just the symbol.

**Acceptance:**
- `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target cargo test -p camel-component-cxf --lib` exits 0 (216+7 unit tests green).
- `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target cargo test -p camel-component-cxf` exits 0 (the declared AGENTS.md local lane for the crate).
- `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target cargo clippy -p camel-component-cxf --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` (from the worktree) exits 0.
- No `unwrap()` outside `#[cfg(test)]` (enforced by `cargo xtask lint-unwrap`).
- `restart_slot` byte-identical to the pinned base — compare the extracted function:
  `diff <(git show main:crates/components/camel-cxf/src/pool.rs | awk '/pub fn restart_slot/,/^    \}$/') <(awk '/pub fn restart_slot/,/^    \}$/' crates/components/camel-cxf/src/pool.rs)` → empty output, exit 0.

- [x] 1.1

### Task 1.2: Real-bridge regression proof, evidence-gated harness probe, and records

**Files:**
- `crates/camel-test/tests/cxf_test/listener.rs` (modified — ONE bounded
  readiness probe added after the existing `wait_mutual_get_ready`; every
  existing assertion preserved unchanged)

**Probe evidence (OBSERVED, `repro-before-1.log`):** the local BEFORE
reproduction failed at listener.rs:1053 (503) with exactly ONE restart
(`Restarting CXF bridge (attempt 1)` 08:42:54.175 → `restarted successfully`
08:42:55.211) and NO `CXF consumer stream opened successfully` line between
the restart and the panic — the consumer had not re-attached when the test
POSTed. Bridge behavior: the SOAP publisher answers GET 200 without checking
the consumer stream (`SoapEndpointPublisher.java:272-275`) while POST checks
stream availability first (`:601-610`) and answers 503 pre-stream. So
`wait_mutual_get_ready` (GET) does not gate on consumer-stream attachment:
the harness assumption "GET 200 ⇒ POST ready" is the residual harness bug.
(The consumer's profile guard is registered once in `Consumer::start` —
consumer.rs:262 — so `consumer_profile_active_for_test` does NOT track
stream attachment and is useless as a probe.)

**Steps:**
1. In `cxf_consumer_mutual_tls_restart_preserves_ca_and_port`, immediately
   after `wait_mutual_get_ready(&client, new_soap_port).await;` (pre-POST),
   add a bounded readiness probe that CANNOT dispatch to the route:
   `wait_until("consumer stream reattached", Duration::from_secs(30),
   Duration::from_millis(250), probe_closure)` where `probe_closure` is an
   async closure that clones what it needs (the TLS material for a fresh
   `mutual_tls_client`, the `new_soap_port`) and performs a mutual-TLS POST
   to `https://127.0.0.1:{new_soap_port}/cxf/test_profile` with a
   deliberately invalid body (e.g. `"<not-soap/>"`, `soapaction` header
   present). POSITIVE proof of attachment (never a bare `!= 503`, which
   would also accept unrelated 404s): the probe treats
   `status == StatusCode::INTERNAL_SERVER_ERROR` AND a body containing
   `no SOAP Body` as attached — the Java bridge rejects a bodyless POST
   after the stream gate and before Rust dispatch with the Sender fault
   `request envelope has no SOAP Body` (SoapEndpointPublisher.java:634,
   fault matrix status 500), while a DETACHED stream answers the pre-stream
   availability gate: HTTP 503 + Retry-After + plaintext, never a SOAP
   fault (SoapEndpointPublisher.java:603-606). The probe therefore returns
   success only on the 500 + fault-string pair and keeps polling on 503.
   The authenticated single-shot POST below stays exactly as-is (same
   client construction, same assertions at lines 1053-1058, same route-hit
   wait).
2. Run the previously failing test ONCE with the built bridge:
   `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target CAMEL_CXF_BRIDGE_BINARY_PATH=/home/shared/rust-camel-worktrees/cxf-refresh-restart-race/bridges/cxf/build/native/cxf-bridge cargo test -p camel-test --features integration-tests --test cxf_test listener::cxf_consumer_mutual_tls_restart_preserves_ca_and_port -- --nocapture`
   capturing the full log to `/home/shared/tmp/cxf-refresh-restart-race/repro-after-1.log`.
3. Stress the race deterministically-bounded: repeat the exact single-test
   command 4 more times (5 total AFTER iterations, exactly one `cargo test`
   run per iteration, no batching), each logged to
   `repro-after-<n>.log`.
4. Per-iteration diagnosis record (park report, per AFTER log): count of
   `Restarting CXF bridge` lines, count of `restarted successfully` lines,
   whether a `CXF consumer stream opened successfully` line follows the last
   restart before the POST, and the replacement pid/port from the announce
   lines. If any AFTER iteration still fails with 503: state whether it was
   zero-restart (pre-stream window), single-restart (same replacement
   pid/port — probe window), or a second restart (product race not fixed) —
   only the third case reopens STAGE 3 on pool.rs; the first two are the
   harness/reattach window and must be reported, not coded around further.
5. Run the full suite:
   `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/cxf-refresh-restart-race/target CAMEL_CXF_BRIDGE_BINARY_PATH=/home/shared/rust-camel-worktrees/cxf-refresh-restart-race/bridges/cxf/build/native/cxf-bridge cargo test -p camel-test --features integration-tests --test cxf_test`
   → exactly `62 passed; 0 failed` (baseline 61 passed / 1 failed).
6. Compile the camel-test integration surface (lane requirement):
   `cargo test -p camel-test --features integration-tests --no-run`.

**Tests:**
- the single-test command in step 2 → exit 0, `test result: ok`, the
  listener.rs:1053 assertion never fires in any of the 5 AFTER iterations.
- the full-suite command in step 5 → exactly `62 passed; 0 failed`.

**Acceptance:**
- 5/5 AFTER single-test iterations pass (BEFORE evidence from
  `repro-before-*.log` stays in the park report for comparison, with the
  single-restart / no-reattach diagnosis quoted).
- Full suite exactly `62 passed; 0 failed` (baseline was 61 passed /
  1 failed; the gate is exact — no "or better" clause).
- The harness probe is the ONLY listener.rs change (`git diff main --
  crates/camel-test/tests/cxf_test/listener.rs` shows exactly one added
  `wait_until` block; all pre-existing assertions intact).
- `cargo test -p camel-test --features integration-tests --no-run` exits 0.

- [x] 1.2
