# Proposal: host-capability-contracts

## Why

A route is a plan. The host that runs it can lack what the plan assumes: a
clock, timers, concurrent branches, detached tasks, blocking threads, state
that outlives one instance, transactions. Today the engine discovers a missing
facility at run time, often as a panic on the first exchange. A native process
provides everything, so the problem is invisible there; any host that provides
less has no way to reject a route at load.

ADR-0103 (accepted 2026-12-06) decides the contract: host requirements are
declared at construction, a restricted host profile is an allowlist, and a
route a profile cannot run is rejected at registration and compilation with a
typed, located error — before it runs. The prototype on `spike/cf-workers-p3`
proved the design works and passed two expert review rounds; this change ports
it under the ADR's names, without the spike's branch-mode and panic-containment
work (landed separately) and without the Worker adapter.

Native behaviour is unchanged: `HostProfile::native()` is the default and never
rejects.

## What Changes

- `camel-api` gains the `host_capability` vocabulary: `HostCapability`
  (13 variants, `#[non_exhaustive]`, pinned `ALL`), `HostRequirements`
  (`Unknown` default, `Declared(set)`, union absorbs to `Unknown`),
  `ClassifiedProcessor`, violation/error types; `CamelError::HostCapability`
  classified `host_capability`.
- `camel-core` gains `host_profile`: `HostProfile::native()` (open-world) and
  `restricted(name)` (allowlist; consumer and producer scheme lists separate),
  a pure walker over `BuilderStep` with no catch-all arm, and admission checks
  at registration and compilation with the typed error carried through
  `DomainError`.
- `BuilderStep` gains a `Classified` variant; every exhaustive match in
  `camel-core`, `camel-builder`, `camel-bundles`, `camel-cli`,
  `camel-integration-test` and the DSL test helpers gains an arm.
- `camel-dsl` and `camel-builder` classify built-in lowerings at construction
  (set_body/set_header literals, log, convert_body_to, stream_cache, content
  negotiation, throw, built-in splitters — marshal/unmarshal stay Unknown,
  the data-format exception);
  `SplitterConfig` carries its expression's requirements, and a claim lapses
  to `Unknown` when the object it describes is replaced.
- Extension-point carriers: registry records for beans and custom languages
  (additive `*_classified` registrations store the declaration with the
  object; the profile holds no name-keyed table), engine-classified named
  enrichment strategies (a fixed built-in set), explicit-`Unknown` layers,
  route-extension declarations for error-handler matchers, security
  policies/authenticators, and the global-error-handler declaration carrier.
  Correction of the earlier brief: `BeanRegistry::register` rejects duplicate
  names and `register_language` rejects re-registration — there is no
  in-place replace; a new registry (fresh context or hot-reload rebuild) is a
  new host.

Excluded: branch execution mode, panic containment, any named restricted
profile or platform adapter, configuration/CLI selection of a profile, claim
verification, ADR-0075 changes.

Affected crates: camel-api, camel-core, camel-dsl, camel-builder,
camel-bean, camel-bundles, camel-cli, camel-integration-test. bd: `rc-fm2rl.1`.

## Acceptance criteria

- Vocabulary compiles in camel-api alone; `CamelError::HostCapability` visible
  at registration and compilation for every admission path; unknown extensions
  rejected by default on restricted profiles; consumer/producer scheme
  allowlists independent; a capability added to `HostCapability` later is not
  granted by default (test iterates `HostCapability::ALL`).
- Parity holds, per surface-representable routes: YAML/JSON/canonical/builder
  fixtures yield the same verdict; the registry binding fixture (same profile
  value, classified registration vs plain registration under one name)
  proves the declaration follows the registry entry; an unregistered name is
  `Unknown` at admission time.
- Review findings from REPORT-PHASE-3 §11 with in-scope dispositions:
  registration skipped the check → fixed and pinned by the per-path admission
  tests (2b); language walk coverage (log/throw/aggregate expressions) →
  normative in the walk-coverage requirement (2a); restricted profiles ignored
  component schemes → normative consumer/producer allowlists (2a/2b); stale
  `extension_requirements` after handler replacement → the reset rule (3b);
  security/authenticator classification → carrier table (3b); protobuf
  `Unknown` → explicit exception assigned to phase 3a; global error handler →
  host-side declaration carrier (3b).
  Branch-mode findings are out of scope (landed separately). Parity holds for
  routes representable on the compared surfaces.
- Native path unchanged: existing suites green; no per-exchange validation.
- Gates: per-phase crate lanes, hexagonal boundary test, fmt, clippy
  `-D warnings`, `bash scripts/gates-local.sh`, `openspec validate`.

## Risk budget

- Source break: `BuilderStep::Classified` (not `#[non_exhaustive]`) and
  `SplitterConfig` field additions break external exhaustive matchers and
  struct literals. Classified under ADR-0090: delete, never hide; commit uses
  the `!:` marker.
- Scope growth in phase 3b is bounded by the ADR carrier rule: every extension
  point gets a carrier or explicit `Unknown` — no new categories invented.
- Disk is tight (~26 G free): prefer `cargo check` / crate-scoped runs; full
  sweep only in the declaring phase.
