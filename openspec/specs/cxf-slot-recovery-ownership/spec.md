# cxf-slot-recovery-ownership Specification

## Purpose
TBD - created by archiving change cxf-refresh-restart-race. Update Purpose after archive.
## Requirements
### Requirement: Slot recovery for a dead bridge process is single-owner

The CXF bridge pool (`CxfBridgePool`) SHALL treat the health monitor as the
single owner of recovery for a dead bridge process. `refresh_slot_channel`
SHALL make its recovery decision while holding the slot process lock and
SHALL return success without attempting a connect or sending any state
transition when recovery is already monitor-owned: slot state `Restarting`,
`Degraded`, `Starting`, or `Stopped`, or a slot whose process is currently
taken. Every caller state write SHALL be an atomic check-and-send with
respect to other state senders (an atomic compare-and-send on the watch
channel gated on the current state) performed while the process lock is
held. A restart demotion (`BridgeState::Restarting` with the attempt counter
reset) SHALL be issued by the pool itself — never by a caller escalation —
only when the slot state claims `Ready` at that atomic check AND the connect
failure was observed against the process stored under the process lock in
that call. Old-generation failure evidence alone SHALL NOT demote a
replacement process; a new failed connect against a replacement (a new dead
generation) legally demotes. `refresh_slot_channel` SHALL report success on
every recovery-handled path so callers never escalate a stale generation;
on a successful connect it SHALL publish the refreshed channel only when the
current state claims `Ready`. The typed transport classification
(`is_transport_status`), the consecutive-failure threshold, the reconnect
policy, the cancellation behavior, and `restart_slot`'s executor semantics
are unchanged by recovery ownership.

#### Scenario: Refresh on monitor-owned recovery sends no second restart

- **GIVEN** a slot whose state is `Restarting` with a non-zero backoff
  attempt (health monitor owns recovery), whose process is taken, and whose
  replacement connector is present but must not be invoked, and a caller
  whose transport failures came from the replaced process generation
- **WHEN** the caller invokes `refresh_slot_channel` while the slot process
  lock is held for the decision
- **THEN** the call returns success without attempting a connect (the
  present connector is never invoked, so a taken process cannot mask a
  broken entry gate), no state transition is sent, the backoff attempt is
  not reset, and the monitor-owned restart proceeds as the only restart

#### Scenario: Stale-Ready slot with a failed current-generation connect demotes exactly once

- **GIVEN** a slot whose state claims `Ready` and whose connect against the
  process stored under the process lock fails inside `refresh_slot_channel`
- **WHEN** the atomic check-and-send observes the state still claiming
  `Ready`
- **THEN** the pool itself sends exactly one `Restarting` transition with
  attempt 0 and reports success to the caller, so no caller escalation runs;
  whereas when the monitor publishes `Degraded` during the connect (on
  either connect outcome) the atomic check fails, the call reports success
  with no further transition, and when the state no longer claims `Ready` no
  publication or demotion is written

#### Scenario: A delayed refresh carrying old-generation evidence does not demote a live replacement

- **GIVEN** the health monitor replaced a dead bridge process and the slot
  now claims `Ready` on the live replacement, while a refresh arrives whose
  transport failures came from the replaced generation
- **WHEN** that refresh runs against the replacement's connector
- **THEN** the call connects through the replacement's connector, reports
  success, keeps the slot `Ready` on the replacement, sends no `Restarting`
  transition, and no caller escalation runs; only a new failed connect
  against the replacement (a new dead generation) legally demotes it. This
  is asserted deterministically at the pool level; the mutual-TLS listener
  end-to-end test (SIGKILL owned pid → health-monitor restart → fresh pid +
  fresh announced port → GET 200 → authenticated POST 200) stays unchanged
  as smoke/regression coverage

