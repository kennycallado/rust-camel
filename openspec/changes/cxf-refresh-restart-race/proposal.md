# Proposal: cxf-refresh-restart-race

## Why

CI on main fails `listener::cxf_consumer_mutual_tls_restart_preserves_ca_and_port`
(`crates/camel-test/tests/cxf_test/listener.rs:1053`, expected 200, got 503) in
runs 51177522576 and 51035906991 — the only CXF change between the last green
run (8c1bf87fb) and the first red run is `b5f5d8453` (typed transport
classifier, mission 804). The classifier changed *when* the consumer requests
recovery; the recovery handoff itself has a race: the consumer-initiated
`CxfBridgePool::restart_slot` unconditionally demotes the slot to
`BridgeState::Restarting`, so a stale restart request — triggered by failures
against the dead process generation — can land *after* the health monitor
already completed its own restart and demote a healthy fresh bridge, forcing a
second restart. The test observes the fresh bridge (GET 200 on the new port),
then its POST hits the second restart window and gets 503. bd: `rc-a89bk`.

## What Changes

- `crates/components/camel-cxf/src/pool.rs` only:
  - `refresh_slot_channel` decides recovery ownership while still holding the
    slot process lock and returns success on every recovery-handled path:
    monitor-owned state or taken process → success with no connect attempt
    and no transition; stale-Ready slot whose current-generation connect
    fails under the lock → the POOL issues exactly one `Restarting` demotion
    itself (atomic check-and-send via `send_if_modified`); live process →
    channel refresh, published only from `Ready`. Callers never escalate a
    stale generation.
  - `restart_slot` is UNCHANGED (frozen executor semantics — an observable
    `Restarting` transition — per canon; it becomes unreachable from the
    transport-failure path because refresh no longer fails there).
- No consumer/producer dispatch-loop changes: reconnect policy, threshold-2
  refresh trigger, typed classification (`is_transport_status`), cancellation,
  metrics, and log levels stay frozen. The frozen `cxf-producer-transport`
  recovery mapping and executor semantics are untouched; the pool-internal
  rule is specified in the new delta.
- New capability delta `cxf-slot-recovery-ownership` in `specs/` (one
  requirement, three scenarios); no existing spec requirement is amended.
- Tests: transition-level pool unit tests with injected connect outcomes
  (no fabricated `BridgeProcess`) plus the real-bridge mTLS listener e2e.
  The reproduction PROVED a residual harness ordering bug (bridge answers
  GET 200 without gating on consumer-stream attachment; POST gates on it →
  pre-stream 503): the harness gets ONE bounded readiness probe (invalid-body
  POST, `status != 503` = attached, never dispatches to the route); all
  200/CA/port assertions stay.

## Acceptance criteria

- The failing test passes reliably with the real bridge (recorded iteration
  counts, stress loop bounded).
- Focused unit tests prove the transitions (injected connect outcomes over
  real lazy channels): refresh on monitor-owned recovery returns success
  with no connect attempt, no transition, and no attempt reset; a stale-Ready
  slot with a failed current-generation connect demotes exactly once with
  success returned (no caller escalation); monitor-wins-before-finalization
  suppresses writes on both connect outcomes; Ready publication on connect
  success. `restart_slot` executor semantics unchanged (Ready → one
  `Restarting{0}`).
- Full `cxf_test` suite with the real bridge at or better than the 61 passed /
  1 failed baseline.

## Risk budget

- Acceptable: refresh_slot_channel grows a state check under the process lock
  (lock is already held during connect today; bounded).
- Out of bounds: changing `is_transport_status`, the threshold, replay
  semantics, the health monitor's own restart loop, or any other crate.
