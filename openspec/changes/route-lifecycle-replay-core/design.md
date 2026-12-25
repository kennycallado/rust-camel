# Design: route-lifecycle-replay-core

## Approach

Extract a pure synchronous lifecycle replay and compaction core (~60 LOC) into `crates/camel-core/src/lifecycle/domain/replay.rs` so `RouteRuntimeAggregate`, `InMemoryRuntimeStore`, and `RedbRuntimeEventJournal::compact` share one source of truth (ADR-0002, ADR-0003, ADR-0018, ADR-0045, ADR-0107).

### Pure domain primitives

1. **Entity helpers:** Add `RuntimeEvent::route_id(&self) -> &str` in `lifecycle/domain/runtime_event.rs` and `RouteRuntimeState::label(&self) -> &'static str` in `lifecycle/domain/route_runtime.rs` (with `RouteRuntimeAggregate::state_label` delegating to it). Derive `PartialEq, Eq` on `RouteRuntimeAggregate`.
2. **Single-route transition (`apply_route_event`):**
   - `apply_route_event(current: Option<(&RouteRuntimeState, u64)>, event: &RuntimeEvent) -> Option<(RouteRuntimeState, u64)>`
   - `RouteRegistered` resets to `Some((RouteRuntimeState::Registered, 0))` (Adopt-on-recovery baseline).
   - `RouteRemoved` returns `None`.
   - `RouteStarted` from `Some(RouteRuntimeState::Starting)` transitions to `Started` with version delta `0` (two-phase start confirmation).
   - All other events, including standalone `RouteStarted` from non-`Starting` or absent state, transition via `RouteRuntimeAggregate::state_from_event` with `current_version.saturating_add(1)` (baseline `0` when absent).
3. **Multi-route replay (`ReplayState`, `replay_step`, `replay_log`):**
   - `ReplayState` holds deterministic `BTreeMap<String, RouteRuntimeAggregate>` (`routes`), `BTreeMap<String, String>` (`statuses`), and `BTreeSet<String>` (`recovered`).
   - `replay_step` calls `apply_route_event`. On `Some((state, version))`, it updates `routes`, `statuses`, and inserts the route ID into `recovered`. On `None`, it removes the route ID from all three collections, preserving `dom(routes) == dom(statuses) == recovered` at every step.
   - `replay_log` folds `replay_step` over `&[RuntimeEvent]` from `ReplayState::default()`.
4. **Pure compaction (`CompactCutoffs`, `compact_cutoffs`, `compact_entries`):**
   - `CompactCutoffs` holds `last_removed_seq: BTreeMap<String, u64>` and `last_registered_seq: BTreeMap<String, u64>`.
   - `observe(&mut self, seq: u64, event: &RuntimeEvent)` records the maximum `seq` per route for `RouteRemoved` and `RouteRegistered` using `max`, making cutoff computation order-independent.
   - `should_drop(&self, seq: u64, event: &RuntimeEvent) -> bool` returns `true` when `seq <= last_removed_seq[route_id]` or `seq < last_registered_seq[route_id]`.
   - `compact_cutoffs` feeds an iterator of `(u64, &RuntimeEvent)` into `observe`. `compact_entries(entries: &[(u64, RuntimeEvent)]) -> Vec<(u64, RuntimeEvent)>` filters entries with `!cutoffs.should_drop(seq, event)` while preserving relative order. For strictly ascending unique `seq` keys (redb's `u64` table invariant), `replay_log(compact_entries(log)) == replay_log(log)` on `(routes, statuses, recovered)`.

### Wiring the three production seams

- **`RouteRuntimeAggregate` (`lifecycle/domain/route_runtime.rs`):** `apply_command` validates the transition and builds `events` without mutating `self`. When `events.is_empty()` (`Start` on `Started`, `Stop` on `Stopped`, `Suspend` on `Suspended`, `Resume` on `Started`), `self.version` stays unchanged (ADR-0018 amendment). For non-empty `events`, each event updates `self` through `apply_route_event` (with `RouteRemoved` advancing `self.version` via `saturating_add(1)`). `begin_start`, `confirm_start`, and `fail` delegate state and version updates to `apply_route_event`, removing all unchecked `+= 1` sites. `commands.rs` keeps its `validation_agg` pre-validation clone because runtime side-effect failures must invoke `aggregate.fail` on the unmodified pre-command version.
- **`InMemoryRuntimeStore` (`lifecycle/adapters/in_memory.rs`):** `recover_from_journal` calls `replay_log(&replayed_events)` and moves `routes`, `statuses`, and `recovered` into `RuntimeStoreState`, deleting the bespoke `apply_replayed_event`, `upsert_replayed_route`, and duplicate `state_label` helpers while keeping gauge seeding, retained `events`, and `seen` command IDs unchanged.
- **`RedbRuntimeEventJournal` (`lifecycle/adapters/redb_journal.rs`):** `compact` streams Pass 1 into `CompactCutoffs::observe`, exits early when `cutoffs.is_empty()`, and filters Pass 2 with `cutoffs.should_drop`. On-disk schema, `JournalEntry` JSON encoding, and threshold trigger remain unchanged. The private `RuntimeEventExt` trait is removed in favor of `RuntimeEvent::route_id`.

### Verification-oracle entry point and lint compliance

Declare `pub(crate) mod replay;` in `lifecycle/domain/mod.rs` and re-export it at crate root in `crates/camel-core/src/lib.rs` as an ungated `#[doc(hidden)] pub mod lifecycle_replay_core`. This gives `verification/` (ADR-0107 §3) access under both default and `--no-default-features` builds without committing internal compaction helpers to the documented v1.0 API or coupling to `export-internal-adapters`. All exported items carry full `///` docs referencing only `pub` paths so `lint-missing-docs-ratchet` (baseline 394) and `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-core --no-deps` pass cleanly. Zero new `pub enum`s are introduced (ADR-0049 compliant).

### Existing test audit

No existing workspace test asserts a version increment on an idempotent no-op. The four idempotent tests in `route_runtime.rs` will gain explicit `version` invariance assertions alongside new parity, `u64::MAX` saturation, and compaction-equivalence tests.

## Affected crates

- `camel-core`: new pure module `src/lifecycle/domain/replay.rs`, updates to `route_runtime.rs`, `runtime_event.rs`, `in_memory.rs`, `redb_journal.rs`, `lifecycle/domain/mod.rs`, and `lib.rs`.
- Docs: dated amendment in `docs/adr/0018-two-phase-route-lifecycle-persistence.md` and matching index note in `CONTEXT-MAP.md`.

## Architecture boundaries

- **Control plane vs data plane (ADR-0001, ADR-0002):** Scoped exclusively to the route lifecycle control plane. No Tower data-plane or component changes.
- **Hexagonal rings (ADR-0003, ADR-0045):** `replay.rs` lives in `lifecycle/domain/` and imports only `std::collections` and sibling domain types. Adapters (`in_memory.rs`, `redb_journal.rs`) depend inward on domain. `hexagonal_architecture_boundaries_test` remains green with no exceptions.
- **Publishability (ADR-0055, ADR-0107):** Zero `vstd` or verification dependencies enter `camel-core`.

## Alternatives considered

- **Documented `pub mod replay` under `lifecycle::domain`:** Rejected. Exposes internal compaction cutoff structs as committed public API and increases API freeze surface if Verus Pilot 1 reaches No-Go.
- **Gate the oracle entry point behind `export-internal-adapters`:** Rejected. `replay.rs` is a pure domain module, not an adapter, and `verification/` should not require adapter exports to test domain logic.
- **Collect all redb entries into a `Vec` during `compact`:** Rejected. Streaming Pass 1 via `CompactCutoffs::observe` preserves redb's bounded-memory two-pass compaction behavior without duplicating logic.
