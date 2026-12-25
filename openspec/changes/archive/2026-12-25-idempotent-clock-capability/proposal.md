# Proposal: idempotent-clock-capability

## Why

Since ADR-0105 the eager idempotent consumer claims a key with an expiry and
keeps a process-local abandoned-token registry whose deadlines are read off the
monotonic clock, and the built-in repositories read a clock on every mutating
operation (`memory` reads `Instant::now`; `redb` reads `SystemTime::now`; Redis
delegates expiry to the server). The host-capability walk still declares only
`SharedState` for `IdempotentConsumer`
(`crates/camel-core/src/host_profile.rs`), so a restricted profile that
provides shared state but no clock capability admits such a route and the code
reads a clock the profile never promised. Reproduced through the real
admission path (`CamelContext::add_route_definition`) on 2026-12-25: an eager
idempotent route is admitted by a SharedState-only restricted profile, and no
combination of withheld clock capabilities rejects it. The drift is wider than
eager: the lazy path reaches the repository's clock-reading `add`, so a lazy
memory- or redb-backed route reads a clock too. This is a wrong claim in the
walk — a defect in the code that made it, in ADR-0103's own terms — not a new
policy. bd: rc-clogm.

## What Changes

- The walk classifies the idempotent consumer's real needs: `eager: true`
  adds `MonotonicClock` (the segment's abandoned-token registry), and the
  bound named repository contributes its own declared requirements in place of
  the fixed `SharedState` proxy.
- Named idempotent repositories become classified registry entries per the
  ADR-0103 extension-carrier rule: the smallest entry is the repository
  object plus its `HostRequirements`. No public API breaks: the plain
  `register_idempotent_repository(name, repo)` stays and records `Unknown`;
  an additive `register_idempotent_repository_classified(name, repo,
  requirements)` records the declaration with the object (mirroring
  `register_language_classified`). The context builder classifies its default
  `memory` registration explicitly at registration (`MonotonicClock` +
  `SharedState`); camel-config's `idempotent_repo` registrations classify
  `redb` (`WallClock` + `SharedState`) and `redis` (`SharedState`, expiry is
  server-side) at theirs.
- Reported, NOT changed here (same kind of drift, sweep outcome): the
  `CachePeekStale` walk arm misses the `WallClock` its staleness comparison
  reads, and `Resequence` misses the `MonotonicClock` its InOut warn
  rate-limit reads; throttle, aggregate, circuit breaker, cache and
  claim-check declarations were verified correct. Each needs its own decision
  and must not ride on this change.
- Explicitly excluded: any new `HostCapability` variant, any `camel-api`
  change at all, any DurableState re-classification of durable backends,
  run-time verification of claims, changes to repository runtime behaviour,
  and classified entries for the cache or claim-check registries (this change
  covers the idempotent registry only).

## Acceptance criteria

- A restricted profile that provides `SharedState` but no clock capability
  rejects an eager idempotent route with a typed `CamelError::HostCapability`
  naming `MonotonicClock` (registration, direct compilation, hot-reload
  prepare and dry run all reject; the ticket's acceptance criterion).
- The same profile admits a Redis-backed lazy idempotent route (the only
  built-in shape that truly needs no clock).
- A restricted profile providing every capability the route declares admits
  the route — no over-rejection.
- The native profile admits every idempotent route; native behaviour is
  unchanged.
- The declaration follows the registry entry, not the name: the same route
  binding the same repository name passes admission in a context whose entry
  was registered with the classified form and is rejected in a context whose
  same-named entry was registered plainly.
- `openspec validate idempotent-clock-capability --type change --json` passes
  with no delta-structure errors.

## Risk budget

- Compatible change class: this adds load-time rejections on restricted
  profiles only; the native profile never rejects, so native behaviour is
  unchanged and verified. Restricted deployments that do not provide the
  needed clock gain a fail-closed load-time rejection they previously escaped
  by a wrong declaration (ADR-0033 posture, ADR-0090 pre-1.0 loud failure, no
  shim).
- Acceptable: a repository registered through the plain API records
  `Unknown`, so a restricted profile rejects routes bound to that name as an
  unclassified extension point (naming the repository) until the host either
  registers it classified or accepts unclassified code; the existing
  pure-walk unit tests that expect the old `SharedState`-only classification
  for `IdempotentConsumer` are updated by the implementing change.
- Out of bounds: run-time enforcement, widening to other EIPs in the same
  commit, changing repository contracts (ADR-0023/0105 unaffected), breaking
  the public registration API, and touching `camel-api` (the walk vocabulary
  `ExtensionKind` lives in `camel-core`).

## Affected crates

- `camel-core`: walk arm; idempotent registry entries gain a
  `HostRequirements` slot; `ExtensionKind` gains an idempotent-repository
  kind; admission-seam lookup reuses `ResolvedExtension::Registered`;
  additive `CamelContext::register_idempotent_repository_classified`; the
  builder's default `memory` registration classified at its registration
  site.
- `camel-config`: the `idempotent_repo` registration arms (`redb`, `redis`)
  use the classified form with the built-ins' declarations.
- Unchanged: `camel-api` (no new vocabulary — `ExtensionKind` is already
  camel-core), `camel-redis-repo` (the Redis repository object is
  constructed by camel-config and does not change), `camel-dsl`,
  `camel-builder`, `camel-processor` (DSL and builder lower to
  `BuilderStep`; the segment already binds the clock — only its declaration
  is new).

References: CONTEXT-MAP.md "Services → Runtime (repository registration)";
ADR-0103 (host capability contracts, extension-carrier clarification),
ADR-0105 (reservation ownership: claim, commit, expiry), ADR-0023, ADR-0099.
