# Proposal: route-lifecycle-replay-core

Tracking issue: bd `rc-cp3ds.3` (parent epic `rc-cp3ds`, prerequisite for Verus Pilot 1 in `rc-cp3ds.4` under ADR-0107).

## Why

`RouteRuntimeAggregate::apply_command` unconditionally executes `self.version += 1` even when an idempotent command returns `Ok(vec![])`. Live execution therefore bumps the aggregate version on no-ops while journal replay does not, creating latent live-versus-replay version drift. In addition, `route_runtime.rs` uses unchecked `+= 1` while `in_memory.rs` uses `saturating_add(1)`, and journal replay and `RedbRuntimeEventJournal::compact` each duplicate state-machine and compaction rules inside adapter modules.

ADR-0107 Pilot 1 requires a small, pure, synchronous core (~60 LOC) shared by live aggregate mutations, in-memory journal recovery, and redb compaction, exposed through a public entry point so the workspace-excluded `verification/` differential oracle can bind against production code without adding `vstd` to workspace crates.

## What Changes

Affected crate: `camel-core` (plus ADR-0018 amendment and `CONTEXT-MAP.md` index note).

Included:
- Fix `RouteRuntimeAggregate::apply_command` so idempotent no-ops returning `Ok(vec![])` leave `version` unchanged, and record this rule as a dated amendment in `docs/adr/0018-two-phase-route-lifecycle-persistence.md`.
- Extract a pure synchronous domain module (`crates/camel-core/src/lifecycle/domain/replay.rs`) implementing `apply_route_event`, `ReplayState`, `replay_step`, `replay_log`, `CompactCutoffs`, `compact_cutoffs`, and `compact_entries` with unified `saturating_add(1)` version arithmetic.
- Add `RuntimeEvent::route_id` and `RouteRuntimeState::label`, derive `PartialEq, Eq` on `RouteRuntimeAggregate`, and wire `RouteRuntimeAggregate`, `InMemoryRuntimeStore::recover_from_journal`, and `RedbRuntimeEventJournal::compact` to the shared pure core.
- Export the pure core through an ungated `#[doc(hidden)] pub mod lifecycle_replay_core` entry point in `crates/camel-core/src/lib.rs` for the `verification/` differential oracle (ADR-0107).

Excluded:
- Creating `verification/`, Verus proofs, or `devShells.verus` (owned by `rc-cp3ds.4`).
- Changing the redb table schema, `JournalEntry` JSON wire format, `RuntimeBus` command semantics, or `commands.rs` side-effect compensation flow.
- Adding `vstd`, `proptest`, or any new dependency to `camel-core`.

## Acceptance criteria

- `RouteRuntimeAggregate::apply_command` does not increment `version` when returning `Ok(vec![])`, and `docs/adr/0018-two-phase-route-lifecycle-persistence.md` records the dated amendment.
- Live command application (`RouteRuntimeAggregate`) and journal replay (`replay_log` / `InMemoryRuntimeStore::recover_from_journal`) converge on identical `(state, version)` across all lifecycle transitions and saturate at `u64::MAX`.
- `RedbRuntimeEventJournal::compact` delegates cutoff and drop decisions to `CompactCutoffs`, preserving replay equivalence on `(routes, statuses, recovered)` and keeping the on-disk redb format unchanged.
- `camel_core::lifecycle_replay_core` compiles with both default features and `--no-default-features`, respects `hexagonal_architecture_boundaries_test`, and passes all `camel-core` quality gates and documentation checks.

## Risk budget

Acceptable: tightening unit test assertions in `camel-core` for no-op version invariance and updating internal helper structure across three lifecycle files in `camel-core`.

Out of bounds: breaking existing `RuntimeBus` behavior, changing redb persistence compatibility, adding contract enums or `vstd` dependencies, or increasing the `camel-core` `missing_docs` ratchet baseline.
