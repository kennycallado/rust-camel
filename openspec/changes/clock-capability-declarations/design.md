# Design: clock-capability-declarations

## Probe evidence (design-time, verified in the worktree at 1b2cda201)

- `BuilderStep::CachePeekStale` arm (`host_profile.rs:1248-1251`) declares
  `SharedState` ("cache repository") and walks the key expression. The processor
  reads `SystemTime::now()` at `cache_eip.rs:894-898`
  (`entry.expires_at.map(|t| t <= SystemTime::now())`) to compute the stale flag it
  sets on the exchange. `SystemTime` is the wall clock, so the step needs
  `HostCapability::WallClock`. The sibling `Cache` arm (line 1245) already declares
  `WallClock` for "entry expiry".
- `BuilderStep::Resequence` arm (`host_profile.rs:1194-1207`) declares
  `BackgroundTasks` ("driver and gap timers") + `SharedState` ("ordering buffer").
  The resequencer's InOut guard reads `clock::now()` (`resequencer/mod.rs:353`) and
  compares `now.duration_since(t) >= INOUT_WARN_INTERVAL`. `clock::now()` is the
  monotonic seam (std `Instant`; `throttler.rs:384` and `delayer.rs:239-240` state
  this), so the step needs `HostCapability::MonotonicClock`.
- No other step under-declares: DynamicRouter + DeclarativeDynamicRouter (lines
  849/864), Throttle (954), Aggregate (1121), eager IdempotentConsumer (1219) and
  CircuitBreaker (~1439) already declare `MonotonicClock`; `Cache` (1245) declares
  `WallClock`; `Delay` (947) declares `AsyncSleep` — its production code awaits the
  seam's timer (`clock::sleep`) and its tests measure tokio virtual time, so it never
  reads a clock value.
- The clock-seam spec requirement ("Production execution paths read time through the
  clock seam") already lists the cache staleness comparison as its one exempt
  `SystemTime` read; this change does not touch the seam.
- Cache repositories carry no registry-entry declaration (plain `NamedRegistry`), so
  the fixed walk declaration is the only claim; there is no per-entry carrier to
  update.

## Approach

Two `self.cap(...)` additions in the walk, existing capability types only:

- `CachePeekStale`: `self.cap(at, "cache", HostCapability::WallClock,
  "stale-while-revalidate expiry check")`
- `Resequence`: `self.cap(at, "resequence", HostCapability::MonotonicClock,
  "InOut warning rate limit")`

Tests: a new `crates/camel-core/tests/cache_resequence_clock_admission_test.rs`
copies the rc-clogm harness conventions (`profile_providing_all_but`,
`restricted_providing`, `build_profiled` via `RuntimeExecutionAdapter`, typed
`CamelError::HostCapability` matching with `location` `steps[0].cache` /
`steps[0].resequence`). Red evidence is captured by running the reject tests before
the fix (each must fail because the route is admitted); the fix turns them green. The
admit-side tests pin exactly the declared capability set, guarding against
over-declaration.

Test routes: `BuilderStep::CachePeekStale { repository: Some("memory"), key:
built-in Simple literal, on_miss: PeekStaleMissPolicy::Stop }` and
`BuilderStep::Resequence {
policy_config: ResequencePolicyConfig::default() }` (batch mode), both from a
`direct:` consumer.

Spec delta: one MODIFIED requirement — "Classified processor representation and the
normative walk". The Resequence row gains `MonotonicClock`; `CachePeekStale` is split
out of the `CacheInvalidate`/`CacheClear`/`CacheStats` row with `WallClock`; all four
canonical scenarios are preserved verbatim; four new admission scenarios are added.

## Affected crates

- camel-core: `src/host_profile.rs` walk, plus a new integration test file under
  `tests/`.
- camel-processor: no change (the read sites stay as they are).

## Architecture boundaries

Runtime-only (camel-core admission seam, ADR-0103). The declarations state what the
host must provide; processor behaviour is unchanged; the data/control plane split is
untouched; DSL, builder, components, languages and services are unaffected.

## Alternatives considered

- Declaring `WallClock` for all cache-family steps uniformly: rejected — it
  over-declares `CacheInvalidate`, `CacheClear` and `CacheStats`, which read no clock
  (the admit-side tests pin the exact set).
- Moving the staleness read through the clock seam: out of scope; the seam
  requirement documents this one `SystemTime` exemption deliberately (the entry's
  expiry is stored as platform `SystemTime`, so a seam comparison would not type-check
  on the JavaScript target).
- Extending the "Idempotent consumer clock capability" requirement: rejected — that
  requirement is idempotent-specific; the walk-table requirement is the normative
  step-to-need mapping for these steps.
