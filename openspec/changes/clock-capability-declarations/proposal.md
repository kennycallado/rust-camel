# Proposal: clock-capability-declarations

## Why

The host-capability walk (`crates/camel-core/src/host_profile.rs`, ADR-0103)
under-declares clock needs for two steps, so a restricted host profile without the
needed clock admits a route it should reject:

- `CachePeekStale` declares only `SharedState`, but the processor computes the
  stale flag from `SystemTime::now()` (`crates/camel-processor/src/cache_eip.rs:897`):
  needs `WallClock`.
- `Resequence` declares `BackgroundTasks` + `SharedState`, but the resequencer reads
  `clock::now()` for the InOut warning rate limit
  (`crates/camel-processor/src/resequencer/mod.rs:353`): needs `MonotonicClock`.

Native hosts are unaffected (the native profile provides everything). Found by code
reading during the rc-clogm probe; bd issue rc-7y3j6 (p3, bug, area:core).

## What Changes

- camel-core: declare `WallClock` for `CachePeekStale` and `MonotonicClock` for
  `Resequence` in the capability walk, using existing capability types. No processor
  behaviour change; no other walk arm changes.
- tests: one red-then-green admission test pair per step in a new
  `crates/camel-core/tests/cache_resequence_clock_admission_test.rs`, mirroring the
  rc-clogm harness (`idempotent_clock_admission_test.rs`).
- specs: amend the `host-capability-contracts` walk table (Resequence row;
  CachePeekStale split out of the shared cache row). Canonical scenario titles
  preserved.

Excluded: no new capability types, no repository-carrier changes for cache
repositories, no clock-seam changes (the staleness `SystemTime` read stays the
documented seam exemption), no docs/ADR/CI changes.

## Acceptance criteria

- One red-then-green admission test per step: a restricted profile providing every
  capability except the step's clock rejects the route through
  `CamelContext::add_route_definition` with the typed `CamelError::HostCapability`;
  a restricted profile providing the capability admits it.
- `openspec validate clock-capability-declarations --type change --json` passes.
- Walk table rows in `openspec/specs/host-capability-contracts` updated for both
  steps.
- No admission change on the native profile.

## Risk budget

Low: two walk-table declarations plus two test pairs. Over-declaration risk is
mitigated by the probe (every other clock-reading step already declares its clock)
and by admit-side tests pinning exactly the declared set. Restricted-profile-only
impact; native admission unchanged.
