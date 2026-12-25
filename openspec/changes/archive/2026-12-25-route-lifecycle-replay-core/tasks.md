# Tasks: route-lifecycle-replay-core

## camel-core (Lifecycle Domain and Export)

### Task 1.1: Extract pure replay and compaction core, fix no-op version bump, and expose verification entry point

**Covers spec requirements:**
- `Idempotent aggregate no-ops preserve version with saturating arithmetic` (Scenarios: Idempotent apply_command no-ops keep version unchanged; Two-phase start and confirm version rules stay consistent; Live version increments saturate at u64::MAX)
- `Pure replay step and log achieve live-versus-replay parity` (Scenarios: Live command sequence and journal replay converge on identical state and version; Standalone RouteStarted and two-phase RouteStarted follow distinct version deltas; Replay saturates version at u64::MAX; Re-registration resets to version 0 and removal clears all three collections)
- `Pure compaction cutoffs preserve replay equivalence` (Scenarios: Removal cutoff drops prior events and preserves later re-registration; Register checkpoint collapses superseded generations; Interleaved multi-route compaction preserves replay equivalence)
- `Verification-oracle entry point respects hexagonal boundaries and documentation gates` (Scenarios: External consumer accesses the oracle entry point without optional features; Hexagonal boundaries and documentation gates remain green)

**Files:**
- `crates/camel-core/src/lifecycle/domain/runtime_event.rs` (modified)
- `crates/camel-core/src/lifecycle/domain/route_runtime.rs` (modified)
- `crates/camel-core/src/lifecycle/domain/replay.rs` (new)
- `crates/camel-core/src/lifecycle/domain/mod.rs` (modified)
- `crates/camel-core/src/lib.rs` (modified)
- `crates/camel-core/tests/lifecycle_replay_core_export_test.rs` (new)

**Steps:**
1. In `crates/camel-core/src/lifecycle/domain/runtime_event.rs`, add an inherent method `pub fn route_id(&self) -> &str` on `RuntimeEvent` returning the `route_id` field for all 9 variants, with a complete `///` doc comment so `missing_docs` count does not increase.
2. In `crates/camel-core/src/lifecycle/domain/route_runtime.rs`:
   - Update the derive attribute on `RouteRuntimeAggregate` to `#[derive(Debug, Clone, PartialEq, Eq)]`.
   - Add an inherent method `pub fn label(&self) -> &'static str` on `RouteRuntimeState` returning `"Registered"`, `"Starting"`, `"Started"`, `"Suspended"`, `"Stopping"`, `"Stopped"`, or `"Failed"`, with a complete `///` doc comment.
   - Delegate `RouteRuntimeAggregate::state_label(&self)` to `self.state.label()`.
3. Create `crates/camel-core/src/lifecycle/domain/replay.rs` importing only `std::collections::{BTreeMap, BTreeSet}` and `crate::lifecycle::domain::{RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent}` (zero Tokio, Tower, Serde, `redb`, `vstd`, application, or adapter imports). Provide full `///` doc comments on every `pub` struct, field, method, and function, referencing only public paths (never `pub(crate)` paths):
   - `pub fn apply_route_event(current: Option<(&RouteRuntimeState, u64)>, event: &RuntimeEvent) -> Option<(RouteRuntimeState, u64)>`:
     - `RuntimeEvent::RouteRegistered { .. }` returns `Some((RouteRuntimeState::Registered, 0))`.
     - `RuntimeEvent::RouteRemoved { .. }` returns `None`.
     - For all other variants, derive `next_state = RouteRuntimeAggregate::state_from_event(event)?`, extract `(current_state, current_version)` from `current` defaulting to `(None, 0)`, set `increment_version = !matches!((event, current_state), (RuntimeEvent::RouteStarted { .. }, Some(RouteRuntimeState::Starting)))`, compute `next_version = if increment_version { current_version.saturating_add(1) } else { current_version }`, and return `Some((next_state, next_version))`.
   - `#[derive(Debug, Clone, Default, PartialEq, Eq)] pub struct ReplayState` with public fields `pub routes: BTreeMap<String, RouteRuntimeAggregate>`, `pub statuses: BTreeMap<String, String>`, and `pub recovered: BTreeSet<String>`.
   - `pub fn replay_step(state: &mut ReplayState, event: &RuntimeEvent)`: look up `current = state.routes.get(route_id).map(|agg| (agg.state(), agg.version()))`; on `Some((next_state, next_version))`, update `state.routes`, `state.statuses` (using `next_state.label().to_string()`), and insert `route_id` into `state.recovered`; on `None`, remove `route_id` from `routes`, `statuses`, and `recovered`.
   - `pub fn replay_log(events: &[RuntimeEvent]) -> ReplayState`: fold `replay_step` over `events` starting from `ReplayState::default()`.
   - `#[derive(Debug, Clone, Default, PartialEq, Eq)] pub struct CompactCutoffs` with public fields `pub last_removed_seq: BTreeMap<String, u64>` and `pub last_registered_seq: BTreeMap<String, u64>`, and methods:
     - `pub fn observe(&mut self, seq: u64, event: &RuntimeEvent)` tracking per-route max `seq` via `(*cur).max(seq)` for `RouteRemoved` and `RouteRegistered`.
     - `pub fn is_empty(&self) -> bool` returning `self.last_removed_seq.is_empty() && self.last_registered_seq.is_empty()`.
     - `pub fn should_drop(&self, seq: u64, event: &RuntimeEvent) -> bool` returning `true` when `last_removed_seq.get(route_id).is_some_and(|&cutoff| seq <= cutoff)` or `last_registered_seq.get(route_id).is_some_and(|&checkpoint| seq < checkpoint)`.
   - `pub fn compact_cutoffs<'a>(entries: impl IntoIterator<Item = (u64, &'a RuntimeEvent)>) -> CompactCutoffs` folding `CompactCutoffs::observe`.
   - `pub fn compact_entries(entries: &[(u64, RuntimeEvent)]) -> Vec<(u64, RuntimeEvent)>` computing `compact_cutoffs`, returning `entries.to_vec()` when `cutoffs.is_empty()`, and otherwise filtering with `!cutoffs.should_drop(*seq, ev)` while preserving relative order.
4. In `crates/camel-core/src/lifecycle/domain/mod.rs`, declare `pub(crate) mod replay;`.
5. Update `RouteRuntimeAggregate` in `crates/camel-core/src/lifecycle/domain/route_runtime.rs` to use `crate::lifecycle::domain::replay::apply_route_event`:
   - In `apply_command`: compute `events` without mutating `self.state` or `self.version`. If `events.is_empty()`, return `Ok(vec![])` without modifying `self.version`. For non-empty `events`, iterate `&events`: on `Some((next_state, next_version))` from `apply_route_event(Some((&self.state, self.version)), event)`, assign both fields; on `None` (`RouteRemoved`), set `self.version = self.version.saturating_add(1)`.
   - In `begin_start`, `confirm_start`, and `fail`: build the event vector first, leave `self.version` untouched on `Ok(vec![])`, and apply emitted events through `apply_route_event(Some((&self.state, self.version)), &event)` so zero unchecked `+= 1` sites remain.
6. In `crates/camel-core/src/lib.rs`, add an ungated wrapper module re-export (matching the existing `supervising_route_controller` / `reload_watcher` wrapper idiom in `lib.rs` to avoid `E0365` private-in-public):
   ```rust
   /// Verification-oracle entry point for the pure route lifecycle replay and
   /// compaction core (ADR-0107, ADR-0018).
   ///
   /// Hidden from public docs; exposed solely for the workspace-excluded
   /// `verification/` differential oracle.
   #[doc(hidden)]
   pub mod lifecycle_replay_core {
       pub use crate::lifecycle::domain::replay::{
           CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries,
           replay_log, replay_step,
       };
   }
   ```
7. Strengthen the 4 existing idempotent tests in `crates/camel-core/src/lifecycle/domain/route_runtime.rs` to assert `agg.version() == version_before`, add the new unit tests in `route_runtime.rs` and `replay.rs`, and create the external-consumer compile/behavior test in `crates/camel-core/tests/lifecycle_replay_core_export_test.rs`.

**Tests:**
- `start_from_started_is_idempotent`, `stop_from_stopped_is_idempotent`, `suspend_from_suspended_is_idempotent`, `resume_from_started_is_idempotent` (`route_runtime.rs`):
  - **setup:** `RouteRuntimeAggregate::new("r1")` driven to `Started`, `Stopped`, or `Suspended`; capture `version_before = agg.version()`.
  - **action:** Call `agg.apply_command` with `Start` (on `Started`), `Stop` (on `Stopped`), `Suspend` (on `Suspended`), or `Resume` (on `Started`).
  - **assert:** Returned events are empty, state is unchanged, and `agg.version() == version_before`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::route_runtime::tests`
  - **expected:** Fails before Step 5 (`agg.version()` increments by 1 on no-ops), passes after Step 5.
- `two_phase_start_and_confirm_version_rules_stay_consistent` (`route_runtime.rs`):
  - **setup:** `RouteRuntimeAggregate::new("r1")` (`Registered`, version `0`).
  - **action:** Call `begin_start()`, `begin_start()` again, `confirm_start()`, `confirm_start()` again.
  - **assert:** After 1st `begin_start`: `Starting` v1 with `[RouteStartRequested]`; after 2nd `begin_start`: `Starting` v1 with `[]`; after 1st `confirm_start`: `Started` v1 with `[RouteStarted]`; after 2nd `confirm_start`: `Started` v1 with `[]`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::route_runtime::tests::two_phase_start_and_confirm_version_rules_stay_consistent`
  - **expected:** Fails to compile before test exists, passes after Step 5.
- `live_version_increments_saturate_at_u64_max` (`route_runtime.rs`):
  - **setup:** Four `RouteRuntimeAggregate::from_snapshot` instances at version `u64::MAX`: `Started` (for `apply_command(Stop)`), `Registered` (for `begin_start()`), `Stopped` (for `fail("boom")`), and `Stopped` (for `apply_command(RouteLifecycleCommand::Remove)`).
  - **action:** Execute each transition.
  - **assert:** Every transition succeeds without panicking or wrapping and retains `version() == u64::MAX`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::route_runtime::tests::live_version_increments_saturate_at_u64_max`
  - **expected:** Panics on overflow in debug builds before Step 5, passes after Step 5.
- `live_command_sequence_and_replay_log_converge` (`replay.rs`):
  - **setup:** Start with `RouteRuntimeAggregate::register("r1")` collecting emitted events in a log vector.
  - **action:** Drive `r1` through `begin_start`, `confirm_start`, idempotent `apply_command(Start)`, `Suspend`, idempotent `Suspend`, `Resume`, idempotent `Resume`, `Reload`, `Fail("err")`, `Stop`, idempotent `Stop`, single-phase `apply_command(Start)`, appending all emitted events to the log, then call `replay_log(&log)`.
  - **assert:** `replayed.routes.get("r1") == Some(&agg)`, `replayed.statuses.get("r1").map(String::as_str) == Some(agg.state_label())`, and `replayed.recovered.contains("r1")`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::live_command_sequence_and_replay_log_converge`
  - **expected:** Fails before `replay.rs` and Step 5 exist, passes after Step 5.
- `standalone_vs_two_phase_route_started_version_deltas` (`replay.rs`):
  - **setup:** Log containing `[RouteRegistered("r-two-phase"), RouteStartRequested("r-two-phase"), RouteStarted("r-two-phase"), RouteRegistered("r-legacy"), RouteStarted("r-legacy"), RouteStarted("r-legacy")]`.
  - **action:** Call `replay_log(&log)`.
  - **assert:** `r-two-phase` is `Started` at version `1`; `r-legacy` is `Started` at version `2` (first `RouteStarted` from `Registered` bumps `0 -> 1`, second `RouteStarted` from `Started` bumps `1 -> 2`).
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::standalone_vs_two_phase_route_started_version_deltas`
  - **expected:** Fails before Step 3, passes after Step 3.
- `replay_step_saturates_at_u64_max` (`replay.rs`):
  - **setup:** `ReplayState` containing `"r1"` at `RouteRuntimeAggregate::from_snapshot("r1", RouteRuntimeState::Started, u64::MAX)` with matching status `"Started"` and `"r1"` in `recovered`.
  - **action:** Call `replay_step(&mut state, &RuntimeEvent::RouteStopped { route_id: "r1".into() })`.
  - **assert:** `"r1"` is `Stopped` at version `u64::MAX`, status is `"Stopped"`, and `recovered` still contains `"r1"`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::replay_step_saturates_at_u64_max`
  - **expected:** Fails before Step 3, passes after Step 3.
- `replay_step_reregister_resets_and_remove_clears_collections` (`replay.rs`):
  - **setup:** Start from `ReplayState::default()` and apply `[RouteRegistered("r1"), RouteStartRequested("r1"), RouteStarted("r1"), RouteSuspended("r1"), RouteResumed("r1")]` (`Started`, version `3`).
  - **action:** Apply `RouteRegistered("r1")`, then apply `RouteRemoved("r1")`, asserting `dom(routes) == dom(statuses) == recovered` inductively after every step.
  - **assert:** After `RouteRegistered`, `"r1"` is `Registered` v0 with status `"Registered"` and present in `recovered`; after `RouteRemoved`, `"r1"` is absent from `routes`, `statuses`, and `recovered`, and all three collections are empty.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::replay_step_reregister_resets_and_remove_clears_collections`
  - **expected:** Fails before Step 3, passes after Step 3.
- `compact_entries_removal_cutoff_preserves_reregistration` (`replay.rs`):
  - **setup:** Entries `[(0, RouteRegistered("r1")), (1, RouteStarted("r1")), (2, RouteRemoved("r1")), (3, RouteRegistered("r1")), (4, RouteStartRequested("r1"))]`.
  - **action:** Call `compact_entries(&entries)` and compare `replay_log` over compacted vs original events.
  - **assert:** Retained sequence keys are `[3, 4]` and `replay_log(&compacted_events) == replay_log(&original_events)`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::compact_entries_removal_cutoff_preserves_reregistration`
  - **expected:** Fails before Step 3, passes after Step 3.
- `compact_entries_register_checkpoint_collapses_generations` (`replay.rs`):
  - **setup:** Three `[RouteRegistered, RouteStartRequested, RouteStarted]` boot generations for `"r1"` at `seq` `0..9`.
  - **action:** Call `compact_entries(&entries)`.
  - **assert:** Retained sequence keys are `[6, 7, 8]` and `replay_log(&compacted_events) == replay_log(&original_events)`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::compact_entries_register_checkpoint_collapses_generations`
  - **expected:** Fails before Step 3, passes after Step 3.
- `compact_entries_interleaved_multi_route_replay_equivalence` (`replay.rs`):
  - **setup:** Interleaved multi-route log across `"a"`, `"b"`, `"c"`, `"d"` with non-contiguous strictly ascending `seq` values (`[10, 15, 22, 40, 41, 70, 99, 105, 200, 250]`) mixing register, start, stop, fail, remove, and re-register (including a route with `Remove` after `Register`, a route with `Register` after `Remove`, a route with no cutoffs, and an empty-log edge case), plus an order-independent check feeding `(seq, &event)` in reverse order to `compact_cutoffs`.
  - **action:** Run `compact_entries` and `replay_log` on both original and compacted streams, and verify `compact_cutoffs` returns identical `CompactCutoffs` regardless of input iteration order.
  - **assert:** `replay_log(&compacted_events) == replay_log(&original_events)` on `routes`, `statuses`, and `recovered`, and reverse-order `compact_cutoffs` equals forward-order `compact_cutoffs`.
  - **command:** `cargo test -p camel-core --lib lifecycle::domain::replay::tests::compact_entries_interleaved_multi_route_replay_equivalence`
  - **expected:** Fails before Step 3, passes after Step 3.
- `external_consumer_uses_lifecycle_replay_core_without_default_features` (`crates/camel-core/tests/lifecycle_replay_core_export_test.rs`):
  - **setup:** Integration test importing `camel_core::lifecycle_replay_core::{CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries, replay_log, replay_step}` and `camel_core::{RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent}`.
  - **action:** Run `apply_route_event`, `replay_step`, `replay_log`, `compact_cutoffs`, and `compact_entries` over a sample multi-event sequence.
  - **assert:** Compacted replay matches uncompacted replay and `ReplayState` / `CompactCutoffs` derives (`Debug`, `Clone`, `Default`, `PartialEq`, `Eq`) work from outside `camel-core`.
  - **command:** `cargo test -p camel-core --no-default-features --test lifecycle_replay_core_export_test && cargo test -p camel-core --test lifecycle_replay_core_export_test`
  - **expected:** Fails to compile before Step 6, passes after Step 6 under both feature sets.

**Acceptance:**
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-core --all-features --all-targets -- -D warnings` exits 0.
- `cargo test -p camel-core --lib lifecycle::domain` passes with 0 failures.
- `cargo test -p camel-core --no-default-features --test lifecycle_replay_core_export_test` and `cargo test -p camel-core --test lifecycle_replay_core_export_test` pass.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` passes.
- `cargo xtask lint-missing-docs-ratchet` exits 0 (count `<= 394` for `camel-core`, baseline file unchanged) and `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core --no-deps` exits 0.
- `cargo xtask lint-unwrap` exits 0 with no new `.unwrap()` in production files.

- [x] 1.1

## camel-core (Lifecycle Adapters)

### Task 1.2: Wire InMemoryRuntimeStore recovery and RedbRuntimeEventJournal compaction to the pure domain core

**Covers spec requirements:**
- `Pure replay step and log achieve live-versus-replay parity` (Scenario: InMemoryRuntimeStore delegates recovery to replay_log)
- `Pure compaction cutoffs preserve replay equivalence` (Scenario: RedbRuntimeEventJournal delegates compaction without format changes)
- `Verification-oracle entry point respects hexagonal boundaries and documentation gates` (Scenario: Hexagonal boundaries and documentation gates remain green)

**Files:**
- `crates/camel-core/src/lifecycle/adapters/in_memory.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/redb_journal.rs` (modified)

**Steps:**
1. In `crates/camel-core/src/lifecycle/adapters/in_memory.rs`:
   - Import `crate::lifecycle::domain::replay::replay_log`.
   - Delete the bespoke private helpers `upsert_replayed_route`, `state_label`, and `apply_replayed_event`.
   - Update `InMemoryRuntimeStore::recover_from_journal` to call `let replayed = replay_log(&replayed_events);`, then populate:
     - `guard.routes = replayed.routes.into_iter().collect();`
     - `guard.statuses = replayed.statuses.into_iter().map(|(route_id, status)| (route_id.clone(), RouteStatusProjection { route_id, status })).collect();`
     - `guard.recovered = replayed.recovered.into_iter().collect();`
   - Preserve metrics gauge seeding (`for status in guard.statuses.values() { metrics.set_route_state(&status.route_id, &status.status); }`), raw retained `guard.events = replayed_events;`, and `guard.seen` command ID loading unchanged.
2. In `crates/camel-core/src/lifecycle/adapters/redb_journal.rs`:
   - Import `crate::lifecycle::domain::replay::CompactCutoffs`.
   - Delete the private `trait RuntimeEventExt` and its `impl RuntimeEventExt for RuntimeEvent` block; all `entry.event.route_id()` calls now resolve to the inherent `RuntimeEvent::route_id(&self)` method added in Task 1.1.
   - Refactor `RedbRuntimeEventJournal::compact`:
     - Pass 1 streams `table.iter()`, deserializes each `JournalEntry`, and calls `cutoffs.observe(seq, &entry.event)`.
     - Early return and commit when `cutoffs.is_empty()`.
     - Pass 2 streams `table.iter()`, deserializes each `JournalEntry`, and pushes `seq` into `to_delete` whenever `cutoffs.should_drop(seq, &entry.event)` is `true`.
     - Leave `EVENTS_TABLE`, `COMMAND_IDS_TABLE`, `JournalEntry` JSON serialization, and `compaction_threshold_events` trigger logic unchanged.
3. Add adapter parity tests in `in_memory.rs` and `redb_journal.rs` verifying `recover_from_journal` parity with `replay_log` and compacted-versus-uncompacted `RedbRuntimeEventJournal` replay equivalence through `InMemoryRuntimeStore`.

**Tests:**
- `in_memory_recovery_matches_replay_log_and_preserves_side_state` (`crates/camel-core/src/lifecycle/adapters/in_memory.rs`):
  - **setup:** `InMemoryRuntimeStore` configured with a `MetricsCollector` recorder and a local `ReplayJournalWithCommandIds` test double (implementing `RuntimeEventJournalPort` and overriding `load_command_ids()` so the five existing `ReplayJournal` struct literals stay untouched) containing mixed events across 3 routes (`r-live`: registered, start requested, started; `r-removed`: registered, started, removed; `r-rereg`: registered, started, removed, registered, failed) plus 2 command IDs (`cmd-1`, `cmd-2`).
  - **action:** Call `store.recover_from_journal().await.unwrap()` and compute `expected = replay_log(&events)`.
  - **assert:** Every route in `expected.routes` loads with matching state and version via `store.load(route_id)`, `r-removed` loads as `None`, `store.take_recovered` returns `true` then `false` for `r-live` and `r-rereg` and `false` for `r-removed`, gauge recorder received statuses for surviving routes only, `store.snapshot_events().await == events`, and `store.first_seen("cmd-1").await.unwrap() == false`.
  - **command:** `cargo test -p camel-core --lib lifecycle::adapters::in_memory::tests::in_memory_recovery_matches_replay_log_and_preserves_side_state`
  - **expected:** Fails before test is added, passes after Step 1.
- `redb_compact_preserves_replay_equivalence_with_in_memory_store` (`crates/camel-core/src/lifecycle/adapters/redb_journal.rs`):
  - **setup:** `RedbRuntimeEventJournal` with `compaction_threshold_events: 1_000` seeded with multiple boot generations for `"declarative"`, a removed route `"gone"`, and a removed-then-re-registered route `"reborn"`.
  - **action:** Recover into `store_before` (`InMemoryRuntimeStore::default().with_journal(journal.clone())`), run `journal.compact().unwrap()`, then recover into `store_after` (`InMemoryRuntimeStore::default().with_journal(journal.clone())`), and compare `replay_log` over pre-compact vs post-compact `load_all()` events as well as `store_before` vs `store_after` loaded aggregates and `take_recovered` markers.
  - **assert:** Post-compact event count is strictly smaller than pre-compact count, `replay_log(&after_events) == replay_log(&before_events)`, and every route's `(state, version, status, recovered)` matches between `store_before` and `store_after`.
  - **command:** `cargo test -p camel-core --lib lifecycle::adapters::redb_journal::tests::redb_compact_preserves_replay_equivalence_with_in_memory_store`
  - **expected:** Fails before test is added, passes after Step 2.
- Existing adapter and integration suites:
  - **setup:** Existing test suites in `in_memory.rs`, `redb_journal.rs`, `runtime_journal_test.rs`, `runtime_commands_test.rs`, `runtime_durable_boundary_test.rs`, and `hexagonal_architecture_boundaries_test.rs`.
  - **action:** Run full `camel-core` unit and integration tests.
  - **assert:** All existing tests pass without modification, confirming redb format compatibility and hexagonal boundary compliance.
  - **command:** `cargo test -p camel-core --lib lifecycle::adapters && cargo test -p camel-core --test runtime_journal_test --test runtime_commands_test --test runtime_durable_boundary_test --test hexagonal_architecture_boundaries_test`
  - **expected:** Passes after Steps 1 and 2.

**Acceptance:**
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-core --all-features --all-targets -- -D warnings` exits 0.
- `cargo test -p camel-core --lib --features test-support` passes with 0 failures.
- `cargo test -p camel-core --test runtime_journal_test --test runtime_commands_test --test runtime_durable_boundary_test --test hexagonal_architecture_boundaries_test` passes.
- `cargo xtask lint-unwrap` and `cargo xtask lint-missing-docs-ratchet` exit 0.

- [x] 1.2

## Documentation (ADR-0018 Amendment and Context Index)

### Task 1.3: Record dated ADR-0018 amendment and update CONTEXT-MAP and camel-core CONTEXT

**Covers spec requirements:**
- `Idempotent aggregate no-ops preserve version with saturating arithmetic` (Scenario: ADR-0018 records the dated amendment)

**Files:**
- `docs/adr/0018-two-phase-route-lifecycle-persistence.md` (modified)
- `CONTEXT-MAP.md` (modified)
- `crates/camel-core/CONTEXT.md` (modified)

**Steps:**
1. In `docs/adr/0018-two-phase-route-lifecycle-persistence.md`, append a dated section `## Amendment (2026-12-25): Idempotent no-op version invariance and saturating arithmetic` written in clear English (no em-dashes, no semicolons in prose, no contractions) stating:
   - `RouteRuntimeAggregate::apply_command` MUST NOT increment `version` when an idempotent command returns `Ok(vec![])`, matching `begin_start` and `confirm_start`.
   - All live aggregate transitions and journal replay transitions share one pure synchronous event-application step (`apply_route_event` in `crates/camel-core/src/lifecycle/domain/replay.rs`) that uses `saturating_add(1)` everywhere so `u64::MAX` saturates without debug panic, release wraparound, or live-versus-replay drift.
   - Reference [ADR-0107](0107-tiered-formal-verification-strategy.md) and bd `rc-cp3ds.3`.
2. In `CONTEXT-MAP.md`, update the ADR-0018 bullet in `## Architecture Decisions` (plain prose, zero backticks, zero `.rs` line citations) to append the 2026-12-25 amendment summary (zero version bump on idempotent no-ops and saturating version arithmetic via the shared pure replay core).
3. In `crates/camel-core/CONTEXT.md`, update the **Journal register-checkpoint compaction** entry so it accurately notes that `RedbRuntimeEventJournal::compact` and `InMemoryRuntimeStore` recovery delegate to the shared pure synchronous domain core in `src/lifecycle/domain/replay.rs`, keeping all path and symbol citations valid for `cargo xtask lint-context-citations`.

**Tests:**
- `adr-0018-noop-version-amendment-check` (doc verification):
  - **setup:** Updated `docs/adr/0018-two-phase-route-lifecycle-persistence.md`, `CONTEXT-MAP.md`, and `crates/camel-core/CONTEXT.md`.
  - **action:** Run `rg -n "Amendment \(2026-12-25\)" docs/adr/0018-two-phase-route-lifecycle-persistence.md`, `cargo xtask lint-doc-links`, `cargo xtask lint-context-citations`, and `cd docs && mdbook test`.
  - **assert:** Dated amendment heading exists in ADR-0018, `lint-doc-links` reports 0 violations, `lint-context-citations` reports 0 violations, and `mdbook test` exits 0.
  - **command:** `rg -n "Amendment \(2026-12-25\)" docs/adr/0018-two-phase-route-lifecycle-persistence.md && cargo xtask lint-doc-links && cargo xtask lint-context-citations && (cd docs && mdbook test)`
  - **expected:** `rg` fails before Step 1, all four checks exit 0 after Steps 1 to 3.

**Acceptance:**
- `docs/adr/0018-two-phase-route-lifecycle-persistence.md` contains the dated 2026-12-25 amendment cross-referencing ADR-0107 and bd `rc-cp3ds.3`.
- `cargo xtask lint-doc-links` exits 0.
- `cargo xtask lint-context-citations` exits 0.
- `cd docs && mdbook test` exits 0.

- [x] 1.3
