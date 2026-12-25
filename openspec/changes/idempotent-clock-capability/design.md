# Design: idempotent-clock-capability

## Approach

The walk's `IdempotentConsumer` arm under-declares. Two independent clock
needs exist after ADR-0105, and today neither is declared:

1. **The processor's own need (eager only).** `IdempotentConsumerSegment`
   binds `clock::now` (monotonic `Instant`) into its `AbandonedTokenRegistry`;
   takeover decisions read deadlines off it, and abandon marks write
   `now + reservation_ttl`. The need is created where the clock is bound — the
   segment constructor — and is independent of the repository backend, so the
   step declares it: `BuilderStep::IdempotentConsumer` with `eager: true`
   adds `MonotonicClock`. The lazy path never reads the processor clock
   (`contains` → child → `add`; the registry is constructed but never
   consulted), so lazy declares none. There is no lease-renewal timer
   (ADR-0105 defers renewal), so no `AsyncSleep` is claimed.
2. **The repository's need (backend-specific).** The built-in memory
   repository reads a monotonic clock in `add`, `claim`, `take_over`,
   `commit` and `release` (expired-claim-is-absent and cap eviction), the
   redb repository reads the wall clock in the same operations (Unix
   milliseconds), and the Redis repository reads none (server-side `PX`
   expiry). A fixed proxy in the step cannot express a per-backend
   difference, so the repository's requirements come from its registry entry.

**Carrier decision: named repositories are host-registry extensions with
their own declaration (ADR-0103 extension carrier); `SharedState` stops being
the proxy.** Rationale and costs:

- *Option A (chosen) — the registry entry carries a full `HostRequirements`
  set.* A claim is bound to the object it describes, which is the 2026-12-07
  clarification precedent for beans and languages ("a name is not an
  object"). The entry is the smallest shape that works: the repository object
  plus a `HostRequirements` slot — no engine-origin metadata, no new
  resolver variant. The walk resolves the name through the admission seam
  (`NamedExtensions`, new `ExtensionKind::IdempotentRepository`) and reuses
  the existing `ResolvedExtension::Registered(requirements)` handling, which
  already enforces a `Declared` set per capability and fails closed on
  anything else. Registration is additive, mirroring
  `register_language`/`register_language_classified` (context.rs:676-708):
  the plain `register_idempotent_repository(name, repo)` keeps its signature
  and records `Unknown`; `register_idempotent_repository_classified(name,
  repo, requirements)` records the declaration with the object. The
  `IdempotentRepository` trait and repository retrieval are untouched, and no
  other registry (cache, claim-check) is generalized — the change covers the
  idempotent registry only. Cost: the registry entry grows one field, the
  builder classifies its default `memory` registration at its site,
  camel-config's `idempotent_repo` arms classify `redb`/`redis` at theirs,
  and pure-walk unit tests need a resolving seam or updated expectations.
  Benefit: per-backend precision — a Redis-backed lazy route on a clock-less
  restricted profile is admitted because it genuinely needs no host clock; a
  memory- or redb-backed route is rejected for exactly the clock it reads; a
  future repository cannot claim by omission.
- *Implication for unclassified repositories on restricted profiles (precise).
  A plain-registered repository resolves to `Registered(Unknown)`, and the
  checker's existing arm rejects that need as an unclassified extension point,
  with the violation naming the repository kind and name. This is fail-closed
  by construction: host admission cannot know what the object reads, so a
  restricted host must either register it through the classified form or take
  responsibility with `accepting_unclassified`. That acceptance waives
  exactly the unclassified rejection — it never waives the step's known
  capability needs, so an eager consumer's `MonotonicClock` still rejects a
  profile that does not provide it even when the repository's own need is
  waived. Unregistered names resolve to `Unresolved` and reject the same way;
  on the native profile the entry plays no role and nothing changes.
  Duplicate registration keeps failing with `AlreadyRegistered`, preserving
  both the original object and its declaration — a re-registration can never
  launder a claim.*
- *Option B (rejected) — the EIP declares a proxy clock set.* Declaring
  `MonotonicClock` + `WallClock` for every idempotent step over-rejects every
  Redis-backed route on a WallClock-less host, cannot express per-backend
  differences at all, and leaves the claim separated from the object — the
  same defect shape this change fixes, moved one level up. Cheaper (a
  walk-only edit), and that saving is the only advantage.

The step's `SharedState` proxy is dropped and subsumed by the entry's
declaration: every built-in entry declares `SharedState` plus its clock, so
the state axis produces no new rejections while the clock axis becomes exact.
Re-classifying durable backends as `DurableState` is deliberately deferred —
it is a separate compatibility decision that must not ride on this change
(recorded as report-only in the proposal).

**Compatibility classification (verified).** This adds a load-time rejection
on restricted profiles only. The native profile is open-world —
`availability` is unconditionally `Ok` — so it never rejects and runtime
behaviour is untouched (probe: an eager idempotent route admits natively
before and after the walk change; nothing in the diff touches the exchange
path). Restricted profiles that do not provide the clock their route needs
now get the typed `CamelError::HostCapability` at registration, direct
compilation, hot-reload prepare and dry run — the four seams share
`validate_route_admission`. `accepting_unclassified` does not waive these:
a known unmet capability is never waived, only unknown requirements are
(ADR-0103 decision 4). The registration API change is additive, so no
existing caller breaks; restricted deployments relying on the old wrong
declaration gain a fail-closed rejection (ADR-0033 posture, ADR-0090
pre-1.0). DSL and canonical routes produce the same verdict as the Rust
builder because all three lower to the same `BuilderStep`. No new
`HostCapability` variant is added, so a restricted profile cannot
accidentally grant anything (the `ALL` slice is unchanged).

## Affected crates

- `camel-core`: the walk arm; idempotent registry entries gain a
  `HostRequirements` slot; `ExtensionKind` gains an idempotent-repository
  kind (the enum is camel-core's, `#[non_exhaustive]`, beside Bean and
  Language); the admission seam reuses `ResolvedExtension::Registered`; the
  additive `register_idempotent_repository_classified`; the builder's
  default `memory` registration classified at its registration site.
- `camel-config`: the `idempotent_repo` registration arms (`redb`, `redis`)
  switch to the classified form with the built-ins' declarations.
- Unchanged: `camel-api` (no vocabulary change — `ExtensionKind` lives in
  camel-core, and `HostCapability`/`HostRequirements` already exist there),
  `camel-redis-repo` (its repository object is constructed by camel-config
  and does not change), `camel-dsl`, `camel-builder` (both lower to
  `BuilderStep` before the walk), `camel-processor` (the segment already
  binds the clock; only its declaration is new).

## Architecture boundaries

The host-capability vocabulary the change touches stays inside `camel-core`:
`ExtensionKind` and `ResolvedExtension` live in `host_profile.rs` beside the
walk; `HostCapability`/`HostRequirements` are camel-api types this change
does not modify. The repository contract remains key-in/clock-agnostic
(ADR-0023, ADR-0105): the repositories keep their injectable clocks and
their runtime behaviour; the change only states what they read. Redis
repository service boundaries (ADR-0063) are untouched — camel-config keeps
constructing the repository object and only changes how it registers it.

## Alternatives considered

- **Proxy clock set at step level** — rejected above (over-rejection, claim
  not bound to the object).
- **Classify only the eager processor clock, keep `SharedState`** — rejected:
  leaves the repository's clock read undeclared (the probe shows lazy
  memory-backed routes read a clock too), so the ticket's drift survives on
  the lazy path.
- **Fold the CachePeekStale/Resequence clock drift into this change** —
  rejected: each needs its own carrier/compatibility decision; the sweep
  findings are reported in the proposal and must not widen this diff.
- **Declare requirements inside the `IdempotentRepository` trait (a trait
  method)** — rejected: runtime objects would carry a load-time claim the
  registry already holds; the trait is a camel-api runtime contract
  (ADR-0023) and must not grow admission vocabulary.
