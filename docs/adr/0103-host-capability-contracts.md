# ADR-0103: Host capability contracts

- Date: 2026-12-06
- Status: Accepted (2026-12-06); implementation in change `rc-fm2rl.1`
- Context: epic `rc-fm2rl` (portability); bd `rc-fm2rl.1`; prototype
  `spike/cf-workers-p3` (`crates/camel-cf-spike/REPORT-PHASE-3.md`, §3
  extension-point audit, two expert review rounds); owner decisions OD-4
  (portability posture) and OD-5 (separate ADRs)
- Amends: none. ADR-0075 is not amended.
- Cross-refs: [ADR-0033](0033-security-defaults-fail-closed-startup-validation.md)
  (fail-closed startup validation),
  [ADR-0034](0034-controlbus-capability-authz.md),
  [ADR-0037](0037-exec-component-fail-closed-capability-model.md),
  [ADR-0050](0050-wasm-sandbox-capability-posture.md) (security
  capabilities; distinct, see decision 9),
  [ADR-0041](0041-component-metadata-capabilities-schema.md)
  (`ComponentCapabilities`; distinct), [ADR-0091](0091-rust-style-policy.md)

## Context

A route is a plan. The host that runs it can lack things the plan
assumes: a clock, timers, concurrent branches, detached or background
tasks, blocking threads, state that outlives one instance, transactions.
Today the engine discovers a missing facility at run time, often as a
panic on the first exchange. A native process provides all of them, so
the problem is invisible there; any host that provides less has no way
to reject a route at load.

The engine cannot infer requirements from a finished processor: a
`BoxProcessor` is opaque. Only the code that builds a processor knows
what it needs. The prototype showed that this knowledge can be declared
at construction for every built-in lowering, that extension points
(closures, beans, custom languages, strategies, layers, security
policies, error-handler matchers) can be enumerated, and that a load-time
check over `BuilderStep` can reject a route with a typed, located error
before it runs, on both the registration and the compilation paths,
without changing native behaviour.

The word "capability" already has a security meaning in this repository
(ADR-0034, ADR-0037, ADR-0050: what a subject or guest is allowed to
do) and a metadata meaning (ADR-0041). "Profile" already names exec
profiles, CXF profiles and configuration profiles. This decision needs a
name that cannot be read as either.

## Decision

1. **Host requirements are declared at construction.** A processor, or
   the code that builds it, states what it needs from the host as
   `HostRequirements`: `Unknown` (the default) or `Declared(set)` of
   `HostCapability`. `Declared(∅)` is an explicit claim of "needs
   nothing"; `Unknown` is not. Under union, `Unknown` absorbs everything:
   a part nobody understood makes the whole not understood.

2. **The vocabulary lives in `camel-api`; the walk and host profiles live
   in `camel-core`.** `camel-api` owns `HostCapability`,
   `HostRequirements`, `ClassifiedProcessor` and the typed error.
   `camel-core` owns `HostProfile` and the walk over `BuilderStep`. No
   `camel-api -> camel-core` edge is added. `OpaqueProcessor` keeps its
   meaning (unknown); classified processors use a sibling
   `BuilderStep::Classified` variant.

3. **Every extension point has a declaration carrier.** Code that the
   walk cannot see into (pre-built processors, closures, predicates and
   expressions, custom strategies, layers, error-handler matchers,
   security policies and authenticators, the global error handler) is
   `Unknown` unless the code that built it declares otherwise. A claim is
   bound to the object it describes: replacing that object resets the
   claim to `Unknown`. Named extensions resolved through a host registry
   (beans, languages, strategies) are classified by the host that
   registered them; built-in languages are classified by the engine.

   *Clarified 2026-12-07 (rc-fm2rl.1):* For extensions resolved by name through a
   host registry, the declaration is stored in the registry entry together with
   the object. Registering without a declaration records `Unknown`. A host
   profile holds no name-keyed classifications: a name is not an object.
   Strategies selected by name from a fixed engine set are built-ins and are
   classified by the engine.

4. **Two kinds of host profile.** `HostProfile::native()` is open-world:
   everything is available and unclassified code is accepted. It is the
   default, and native behaviour is unchanged. A restricted profile is an
   allowlist: it provides nothing until the host provides it, rejects
   `Unknown`, allows no consumer and no producer endpoint scheme until the
   host lists them (consumer and producer lists are separate), and leaves
   a capability added to `camel-api` later unavailable until a host
   provides it on purpose. A host may accept unclassified code
   explicitly; it then takes responsibility for it.

5. **State is three capabilities, not one.** Instance-local, shared, and
   durable state are separate. Accepting instance-local state never
   provides the other two.

6. **The check is exhaustive by construction.** The walk over
   `BuilderStep` has no catch-all arm, so a new step variant does not
   compile until it is classified. `HostCapability` is
   `#[non_exhaustive]` with a pinned list of all variants.

7. **Rejection is typed and happens at load.** A route a profile cannot
   run is rejected at registration and at compilation (which also serves
   hot reload and dry run), as `CamelError::HostCapability` carrying every
   violation with route, location, missing requirement, whose limit it
   is, and the profile's reason. The error stays typed across the
   registration port; it is never flattened to text. This is the
   fail-closed load-time posture of ADR-0033 applied to host facilities.

8. **Classifications are claims, not enforcement.** A declaration is as
   trustworthy as the code that makes it, and is trusted the way that
   code is trusted. The engine does not verify that a processor declared
   as needing nothing does not sleep or spawn. A restricted profile is a
   correctness and portability contract, **not a security boundary**.
   Untrusted code is contained by the mechanisms of ADR-0050, not by a
   host profile.

9. **Terminology.** The domain term is *host capability*: what an
   execution host provides. It is always qualified and never shortened to
   "capability". *Security capabilities* (ADR-0034, ADR-0037, ADR-0050)
   are what a subject or guest is permitted to do; *component
   capabilities* (ADR-0041) describe component metadata. A *host profile*
   is a runtime admission contract that an embedding host installs; a CLI
   *flavor* is a build-time selection of which components a binary
   contains. A flavor never implies a host profile.

10. **Portability posture (OD-4).** Supported distribution targets are
    the release-matrix targets. A restricted host profile, and compiling
    library crates for a WASM target, is evidence that the engine can
    describe a narrower host; it is not a support claim for any target.

## Alternatives considered

- **Infer requirements from the compiled pipeline.** Rejected: a
  `BoxProcessor` is opaque, and inference would silently accept
  anything it could not see.
- **Add a requirements field to `OpaqueProcessor`.** Rejected: a public
  tuple struct with over a hundred construction and pattern sites; a
  breaking change with no gain over a sibling type.
- **A side table keyed by step index in `RouteDefinition`.** Rejected:
  indices shift under nesting and rewriting, and the claim would be
  separated from the processor it describes.
- **Vocabulary in `camel-core`.** Rejected: the builder, the DSL and
  `camel-api` types (`SplitterConfig`) would depend on core for words.
- **Default to "needs nothing".** Rejected: every unclassified closure
  would pass a restricted host and fail at run time, which is the
  problem being solved.
- **Restricted profiles as deny-lists.** Rejected: a capability or
  component added later would become available by accident.
- **One state capability.** Rejected: per-instance state (a token
  bucket) and shared state (an aggregator) make different promises; one
  bit either over-admits or over-rejects.
- **Reuse the security capability types or vocabulary.** Rejected: it
  would let a reader take a portability check for an authorization
  decision.
- **Verify claims at run time (a deny-everything clock or spawn
  harness).** Not rejected, deferred: useful as a test aid, not a
  precondition for the contract.

## Consequences

- Native behaviour is unchanged: the native profile is the default and
  never rejects.
- `BuilderStep` gains a variant. Every exhaustive `match` on it, in and
  out of the workspace, needs one arm. This is a source break for
  external exhaustive matchers.
- `SplitterConfig` carries the requirements of its expression; external
  struct-literal construction breaks. Built-in splitters gain classified
  constructors so the Rust builder and the DSL agree.
- YAML, canonical routes and the Rust builder produce the same verdict
  for the same route, because built-in lowerings classify where they
  build the processor.
- On a restricted host, closures, beans, custom languages, custom
  strategies and layers are rejected unless the author or the host
  classifies them. This is the intended default.
- A host-supplied global error handler needs a host-side declaration;
  without it a restricted host rejects every route that relies on a
  handler with policies. The carrier is part of the implementing change.
- A wrong claim is a defect in the code that made it, found at run time
  as today. A verification harness or lint can be added later without
  changing this decision.
- `CamelError` gains `HostCapability` (classified as
  `host_capability`); `CamelError` is `#[non_exhaustive]`, so this is
  additive.

## What this ADR does not decide

- Branch execution semantics (how parallel EIPs run on a host, ordering,
  cancellation, panic containment). OD-5 assigns them to a separate ADR.
  This ADR only places host choices in the host profile.
- Any named restricted profile for a specific platform, and any platform
  adapter.
- How a deployment selects a host profile from configuration or the
  CLI. No such surface is added.
- Target-specific clocks, timers or dependency selection.
- Arbitrary egress, storage providers, or a generic platform trait.
- Verification of classification claims.
- The normative behaviour of the walk, the profile API and the
  extension-point table. They live in the OpenSpec change for
  `rc-fm2rl.1`.
