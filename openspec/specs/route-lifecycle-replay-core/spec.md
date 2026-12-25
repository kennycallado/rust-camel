# route-lifecycle-replay-core Specification

## Purpose
TBD - created by archiving change route-lifecycle-replay-core. Update Purpose after archive.
## Requirements
### Requirement: Idempotent aggregate no-ops preserve version with saturating arithmetic

`RouteRuntimeAggregate::apply_command` SHALL NOT increment `version` when an idempotent command returns `Ok(vec![])`. `RouteRuntimeAggregate::begin_start` and `RouteRuntimeAggregate::confirm_start` SHALL likewise leave `version` unchanged when returning `Ok(vec![])`. Every version-advancing mutation on `RouteRuntimeAggregate` (`apply_command`, `begin_start`, `fail`) SHALL advance `version` with saturating addition (`saturating_add(1)`) so `u64::MAX` saturates without debug panic or release wraparound. `docs/adr/0018-two-phase-route-lifecycle-persistence.md` SHALL record the zero version bump on idempotent no-ops and saturating arithmetic rule as a dated amendment.

#### Scenario: Idempotent apply_command no-ops keep version unchanged

- **GIVEN** a `RouteRuntimeAggregate` in state `Started`, `Stopped`, or `Suspended` at version `v`
- **WHEN** an idempotent command is applied (`Start` on `Started`, `Stop` on `Stopped`, `Suspend` on `Suspended`, or `Resume` on `Started`)
- **THEN** `apply_command` returns `Ok(vec![])`
- **AND** `aggregate.state()` and `aggregate.version()` remain unchanged at `v`

#### Scenario: Two-phase start and confirm version rules stay consistent

- **GIVEN** a `RouteRuntimeAggregate` in state `Registered` at version `0`
- **WHEN** `begin_start` is called, followed by an idempotent `begin_start`, followed by `confirm_start`, followed by an idempotent `confirm_start`
- **THEN** the first `begin_start` transitions to `Starting` at version `1` emitting `RouteStartRequested`
- **AND** the second `begin_start` returns `Ok(vec![])` leaving state `Starting` at version `1`
- **AND** the first `confirm_start` transitions to `Started` at version `1` emitting `RouteStarted`
- **AND** the second `confirm_start` returns `Ok(vec![])` leaving state `Started` at version `1`

#### Scenario: Live version increments saturate at u64::MAX

- **GIVEN** a `RouteRuntimeAggregate` constructed at version `u64::MAX`
- **WHEN** a version-advancing transition runs (`apply_command`, `begin_start`, or `fail`)
- **THEN** the transition succeeds without panicking or wrapping
- **AND** `aggregate.version()` equals `u64::MAX`

#### Scenario: ADR-0018 records the dated amendment

- **GIVEN** `docs/adr/0018-two-phase-route-lifecycle-persistence.md`
- **WHEN** the ADR is read after this change
- **THEN** it contains a dated amendment recording that idempotent no-op commands returning no events do not bump `version` and that live and replay paths share saturating version arithmetic

### Requirement: Pure replay step and log achieve live-versus-replay parity

The lifecycle domain SHALL provide a pure synchronous single-route transition function `apply_route_event` and multi-route replay functions `replay_step` and `replay_log` over `ReplayState { routes, statuses, recovered }` shared by both `RouteRuntimeAggregate` and `InMemoryRuntimeStore::recover_from_journal`. `RouteRegistered` SHALL reset the route to `Registered` at version `0`. `RouteStartRequested` SHALL transition to `Starting` with version incremented by `1` (saturating). `RouteStarted` SHALL transition to `Started` with version delta `0` when the current state is `Starting`, and with version incremented by `1` (saturating, starting from `0` when absent) otherwise. `RouteStopped`, `RouteSuspended`, `RouteResumed`, `RouteReloaded`, and `RouteFailed` SHALL transition to their respective states with version incremented by `1` (saturating). `RouteRemoved` SHALL remove the route from `routes`, `statuses`, and `recovered`. After every `replay_step`, `recovered` SHALL equal the exact key set of `routes` and `statuses`. `InMemoryRuntimeStore::recover_from_journal` SHALL delegate projection reconstruction to `replay_log` while keeping metrics gauge seeding, retained raw `events`, and `seen` command IDs unchanged.

#### Scenario: Live command sequence and journal replay converge on identical state and version

- **GIVEN** a route driven through a sequence of valid lifecycle commands including register, two-phase or single-phase start, idempotent no-ops, suspend, resume, reload, fail, and stop
- **WHEN** all emitted `RuntimeEvent`s are replayed from empty state via `replay_log`
- **THEN** the replayed aggregate in `ReplayState.routes` matches the live `RouteRuntimeAggregate` in both `state()` and `version()`
- **AND** `ReplayState.statuses` matches `aggregate.state_label()` and `ReplayState.recovered` contains the route ID

#### Scenario: Standalone RouteStarted and two-phase RouteStarted follow distinct version deltas

- **GIVEN** two event logs for routes `r-two-phase` (`[RouteRegistered, RouteStartRequested, RouteStarted]`) and `r-legacy` (`[RouteRegistered, RouteStarted]`)
- **WHEN** `replay_log` processes both logs
- **THEN** `r-two-phase` reaches `Started` at version `1`
- **AND** `r-legacy` reaches `Started` at version `1`
- **AND** replaying a second `RouteStarted` on an already `Started` route advances its version by `1`

#### Scenario: Replay saturates version at u64::MAX

- **GIVEN** a `ReplayState` whose route is at version `u64::MAX` in state `Started`
- **WHEN** `replay_step` applies `RouteStopped` for that route
- **THEN** the route transitions to `Stopped` at version `u64::MAX` without panicking or wrapping

#### Scenario: Re-registration resets to version 0 and removal clears all three collections

- **GIVEN** a `ReplayState` containing a `Started` route `r1` at version `3`
- **WHEN** `replay_step` applies `RouteRegistered` for `r1`, then `RouteRemoved` for `r1`
- **THEN** after `RouteRegistered`, `r1` is `Registered` at version `0` with status `"Registered"` and present in `recovered`
- **AND** after `RouteRemoved`, `r1` is absent from `routes`, `statuses`, and `recovered`

#### Scenario: InMemoryRuntimeStore delegates recovery to replay_log

- **GIVEN** an `InMemoryRuntimeStore` backed by a journal containing registered, started, and removed routes plus command IDs and a `MetricsCollector`
- **WHEN** `recover_from_journal` executes
- **THEN** surviving routes are loaded with identical state and version to `replay_log`, `take_recovered` returns `true` once per surviving route and `false` for removed routes, route-state gauges are seeded for surviving routes, and retained raw `events` and `seen` command IDs match the journal

### Requirement: Pure compaction cutoffs preserve replay equivalence

The lifecycle domain SHALL provide pure compaction primitives `CompactCutoffs` (`observe`, `is_empty`, `should_drop`), `compact_cutoffs`, and `compact_entries`. For each route ID, `CompactCutoffs` SHALL track the maximum sequence number of `RouteRemoved` (`last_removed_seq`) and `RouteRegistered` (`last_registered_seq`). `should_drop(seq, event)` SHALL return `true` if and only if `seq <= last_removed_seq[route_id]` or `seq < last_registered_seq[route_id]`. For any sequence-ordered log with strictly ascending unique `seq` keys, replaying the compacted events with `replay_log` SHALL produce the exact same `ReplayState` (`routes`, `statuses`, `recovered`) as replaying the uncompacted log. `RedbRuntimeEventJournal::compact` SHALL delegate cutoff accumulation and drop filtering to `CompactCutoffs` without altering the redb table schema, `JournalEntry` JSON encoding, or compaction threshold trigger.

#### Scenario: Removal cutoff drops prior events and preserves later re-registration

- **GIVEN** a sequence-tagged log for route `r1` containing `[(0, RouteRegistered), (1, RouteStarted), (2, RouteRemoved), (3, RouteRegistered), (4, RouteStartRequested)]`
- **WHEN** `compact_entries` compacts the log
- **THEN** entries at `seq` 0, 1, and 2 are dropped and entries at `seq` 3 and 4 are retained in order
- **AND** `replay_log` over the compacted events equals `replay_log` over the original events

#### Scenario: Register checkpoint collapses superseded generations

- **GIVEN** a sequence-tagged log containing three `[RouteRegistered, RouteStartRequested, RouteStarted]` boot generations for route `r1`
- **WHEN** `compact_entries` compacts the log
- **THEN** all entries with `seq` strictly less than the final `RouteRegistered` are dropped
- **AND** the final generation of three entries survives intact with identical `replay_log` output

#### Scenario: Interleaved multi-route compaction preserves replay equivalence

- **GIVEN** an interleaved sequence-tagged log across multiple routes mixing registrations, starts, stops, failures, removals, and re-registrations with strictly ascending unique `seq` values (including non-contiguous gaps)
- **WHEN** `compact_entries` compacts the log
- **THEN** `replay_log` over the compacted events produces a `ReplayState` equal to `replay_log` over the uncompacted events on `routes`, `statuses`, and `recovered`

#### Scenario: RedbRuntimeEventJournal delegates compaction without format changes

- **GIVEN** a `RedbRuntimeEventJournal` storing serialized `JournalEntry` rows in redb
- **WHEN** `compact` executes
- **THEN** it uses `CompactCutoffs::observe`, `is_empty`, and `should_drop` to select deleted sequence keys
- **AND** existing redb schema, JSON serialization format, and compaction tests continue passing unchanged

### Requirement: Verification-oracle entry point respects hexagonal boundaries and documentation gates

`camel-core` SHALL re-export the pure lifecycle replay and compaction core through an ungated `#[doc(hidden)] pub mod lifecycle_replay_core` module at crate root while keeping `lifecycle::domain::replay` as `pub(crate)`. The domain module SHALL depend only on `std` and sibling `lifecycle::domain` types, with zero Tokio, Tower, Serde, `redb`, `vstd`, application, or adapter imports. Every exported item in the module SHALL carry complete `///` documentation referencing only public paths so `lint-missing-docs-ratchet` stays at or below the existing `camel-core` baseline and `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core --no-deps` passes. No new `pub enum` SHALL be added.

#### Scenario: External consumer accesses the oracle entry point without optional features

- **GIVEN** an external crate path-depending on `camel-core` with `default-features = false`
- **WHEN** it imports `camel_core::lifecycle_replay_core::{apply_route_event, replay_step, replay_log, ReplayState, CompactCutoffs, compact_cutoffs, compact_entries}`
- **THEN** compilation succeeds without enabling `export-internal-adapters` or any other feature

#### Scenario: Hexagonal boundaries and documentation gates remain green

- **GIVEN** the implemented `replay.rs` module and `lib.rs` re-export
- **WHEN** `hexagonal_architecture_boundaries_test`, `cargo xtask lint-missing-docs-ratchet`, and `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core --no-deps` run
- **THEN** all three checks pass with zero violations and without raising `missing_docs_baselines.toml`

