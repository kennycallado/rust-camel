# Proposal: transacted-aggregate-wiretap-capabilities

## Why

The host-capability walk (`crates/camel-core/src/host_profile.rs`, ADR-0103)
under-declares what three lowerings execute, so a restricted `HostProfile`
admits routes whose code reads clocks or waits on timers the profile never
provided:

- `Transacted` (walk arm at `host_profile.rs:1275-1284`) declares only
  `Transactions`, but `TransactedSegment::run_in`
  (`crates/camel-core/src/transacted_segment.rs`) reads
  `tokio::time::Instant::now()` (lines 228, 269, 275; also `finalize` at 359)
  and awaits `tokio::time::sleep_until(block_abs)` (lines 288, 304) for the
  open/body block deadlines: needs `MonotonicClock` + `AsyncSleep`.
- `Aggregate` (walk arm at `host_profile.rs:1111-1124`) declares
  `BackgroundTasks` + `MonotonicClock` + `SharedState`, but
  `AggregatorService` awaits `clock::sleep(timeout)` in `spawn_timeout_task`
  (`crates/camel-processor/src/aggregator.rs:1234`) and
  `clock::timeout(Duration::from_secs(5), ...)` in `shutdown_inner`
  (`aggregator.rs:604`): needs `AsyncSleep` in addition.
- `WireTap` (walk arm at `host_profile.rs:816-824`) declares `DetachedTasks`
  (plus the tap-target producer URI), but `WireTapLifecycle::shutdown` awaits
  `clock::timeout(grace, tracker.wait())`
  (`crates/camel-processor/src/wire_tap.rs:240`, default `shutdown_grace` 5 s):
  needs `AsyncSleep` in addition.

Per ADR-0103 decision 8 a wrong declaration is a defect in the code that made
it. Native open-world profiles are unaffected; restricted admission currently
over-admits these steps. bd issue rc-w1v34 (p2, bug, area:core).

## What Changes

- camel-core: four capability additions across three walk arms (two in the
  Transacted arm), using existing `HostCapability` variants (no new variants).
  `needed_for` strings:
  Transacted `MonotonicClock` ("block/open deadline clock") and `AsyncSleep`
  ("block/open deadline sleep"); Aggregate `AsyncSleep` ("timeout task sleep /
  shutdown handoff timeout"); WireTap `AsyncSleep` ("shutdown drain grace
  timeout"). No processor behaviour change; no other walk arm changes.
- tests: four red-then-green restricted-profile admission rejection tests
  (Transacted without `MonotonicClock`, Transacted without `AsyncSleep`,
  Aggregate without `AsyncSleep`, WireTap without `AsyncSleep`) plus three
  admission tests pinning exactly the declared set per step; walk-level unit
  test expectations updated for the three steps
  (`transacted_needs_transactions`, `aggregate_needs_shared_state_background_
  and_clock`, `wire_tap_needs_detached_tasks`).
- specs: amend the `host-capability-contracts` walk table rows for `Transacted`,
  `Aggregate` and `WireTap`. All canonical scenario titles preserved.

Excluded: no new capability variants, no raw-tokio-time migration of
`transacted_segment` to the `camel_api::clock` seam, no processor behaviour
change, no `BackgroundTasks` additions to Transacted/WireTap, no docs/ADR/CI
changes.

## Acceptance criteria

- Walk declarations: `Transacted` = `Transactions` + `MonotonicClock` +
  `AsyncSleep`; `Aggregate` = `BackgroundTasks` + `MonotonicClock` +
  `SharedState` + `AsyncSleep`; `WireTap` = `DetachedTasks` + `AsyncSleep`
  (producer URI need unchanged).
- One red-then-green admission rejection test per missing capability: a
  restricted profile providing every capability except the named one rejects
  the route through `CamelContext::add_route_definition` with the typed
  `CamelError::HostCapability` (asserted capability, exact `steps[0].…`
  location, verbatim `needed_for`); a restricted profile providing exactly the
  declared set admits it. Transacted fixtures register a no-database `pg`
  transaction manager (walk seam, never opens a session) and install a
  PostgreSQL URL catalog before admission — registration resolves the
  datasource before host admission, even for an empty block. WireTap fixtures
  register the built-in mock producer (`mock:` scheme allowlisting alone does
  not install it).
- Walk table rows in `openspec/specs/host-capability-contracts` updated for the
  three steps; canonical scenarios preserved verbatim.
- No admission change on the native profile; no processor runtime change.

## Risk budget

Low: four walk-table capability declarations across three arms plus four
admission rejection tests, three admission tests and three unit-test updates.
Over-declaration causes false rejections (a restricted host that could run the
route is rejected), so the admit-side tests pin exactly the declared set.
Restricted-profile-only impact; native admission unchanged; raw-time migration
explicitly out of scope.
