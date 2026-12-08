# Design: host-capability-contracts

## Approach

Port the proven prototype (`spike/cf-workers-p3`, REPORT-PHASE-3 §3/§11/§12 —
two expert review rounds, full gate table; this is the behavioral-probe record:
no DB/driver/broker semantics are involved) under ADR-0103's names. Read the
spike with `git show spike/cf-workers-p3:<path>`; never merge the branch.

Name mapping (binding): `Capability`→`HostCapability`, `Requirements`→
`HostRequirements`, `Requirement`→`HostRequirement`, `CapabilityViolation`→
`HostCapabilityViolation`, `CapabilityError`→`HostCapabilityError`,
`ExecutionProfile`→`HostProfile`, `camel_api::capability`→
`camel_api::host_capability`, `camel_core::route_capability`→
`camel_core::host_profile`, `CamelError::Capability`→
`CamelError::HostCapability`, `DomainError::Capability`→
`DomainError::HostCapability`. `HostCapabilityViolation`'s Display names "host capability …"; the error
header reads "route rejected by host profile '…'").
`Unavailability` and `ExtensionKind` keep their names. Not ported: `single_thread_cooperative`, `with_branch_concurrency`,
`branch_concurrency`, `BranchConcurrency` import, branch-mode scoping wrappers,
panic-containment behaviour changes, and `ExecutionProfile::classify_extension`
(superseded by registry records per the ADR clarification `39662d62d`).

- **camel-api** `src/host_capability.rs`: the vocabulary + `ClassifiedProcessor`
  (moved out of the spike's `processor.rs`; re-exported at the crate root).
  `HostCapability` is `#[non_exhaustive]` with `ALL` pinned in declaration
  order (13 variants, ordinal test). `HostRequirements::{Unknown, Declared(BTreeSet)}`,
  `union` absorbs to `Unknown`, no `None` variant. `CamelError::HostCapability`
  (`#[error(transparent)]`, `#[from]`, mirroring `Transaction`) with arms in
  `classify` ("host_capability"), `variant_name`, and the manual `Clone`.
- **camel-core** `src/host_profile.rs`: `HostProfile::native()` (open-world,
  default; unclassified accepted, schemes left to the registry, every
  capability available; admission is unconditional and the native chain
  exposes no restricting mutators) and `restricted(name)` returning the
  restricted construction chain — `provides`, `without` (capability + whose
  limit + reason), `accepting_instance_state`, `accepting_unclassified`,
  `with_consumer_schemes`, `with_component_schemes` — convertible into
  `HostProfile` (type-state: restricting mutators do not exist on the native
  chain, so native admission cannot be restricted). The profile holds no
  name-keyed classifications (ADR-0103 clarification `39662d62d`: a name is
  not an object). A pure collector turns a `RouteDefinition` into needs
  (emitting `Named(kind, name)` for beans/languages); a checker compares them
  with the profile and resolves named needs through a `&dyn` named-extension
  lookup passed to the checker — an object safe `NamedExtensions` that
  resolves a (kind, name) to the registered implementation: an engine-provided
  built-in (engine classification applies; a named-language need carries its
  expression source so engine rules see `${date:…}` vs a plain expression),
  a registered custom entry (its recorded declaration), or unresolved
  (`Unknown`); unregistered → `Unknown`; public
  `validate_route_capabilities(route, profile, lookup)` and
  `validate_error_handler_capabilities(route_id, handler, declared, profile, lookup)`
  (the handler helper takes the admitted route's id so inherited
  global-handler violations retain it, emitting `global_error_handler...`
  locations itself).
  The walker stays pure and its match over `BuilderStep` has no catch-all arm.
- **`BuilderStep::Classified(ClassifiedProcessor)`**: `Processor(OpaqueProcessor)`
  keeps its meaning (unknown). Downstream arms (binding, from the spike):
  `span_label` → `None`; `to_uri_metadata`/`span_kind_hint` → grouped with
  `Processor`; `canonical_step_name` → `"processor"`; `canonicalize_step` →
  falls through to the canonical-v2 rejection path; `stream_collision` →
  leaf (not scanned); `camel-cli` beans walk and `camel-integration-test`
  tier walk → leaf; DSL test drivers drive `cp.processor()` like
  `Processor(op.0)`.
- **Admission**: `RouteController::add_route` and `build_managed_route`
  validate before building; `compile_route_impl` validates (serving hot-reload
  prepare and dry-run). The registration port impl (`RuntimeBus`'s
  `RouteRegistrationPort`) must preserve the variant typed — today it carries
  `Transaction` typed and stringifies other errors; `HostCapability` joins the
  typed set (the `TransactionError` precedent). The domain layer carries it as
  `DomainError::HostCapability(HostCapabilityError)` in `domain/error.rs`.
  `CamelContextBuilder` gains `host_profile` (default `native()`), flowed into
  the controller and compiler. Endpoint scheme allowlists: consumer URIs
  (`from`) and producer URIs (`to`, wire-tap, enrich, DLC, unit-of-work hooks)
  checked separately; `None` lists on native leave resolution to the registry.
- **Classification**: DSL/builder lowerings that build processors from
  literals emit `BuilderStep::Classified(ClassifiedProcessor::pure(..))`;
  expression-valued forms stay declarative and are classified by the walker.
  `SplitterConfig` gains `expression_requirements` with the claim bound to the
  expression it was made for (`vouched_expression`); assigning a different
  expression makes it lapse to `Unknown`; classified constructors
  `body_lines()`/`body_json_array()`; builder escape hatch `process_classified`.
  `RouteDefinition::extension_requirements` (default `Unknown`) carries
  error-handler matchers, `on_steps`, breaker fallback, security declarations;
  `with_error_handler`, `with_circuit_breaker(fallback)`, `with_security_*`
  reset it. The global error handler gets a host-side declaration carrier,
  checked only for routes that rely on it (no handler of their own).

## Affected crates

camel-api (vocabulary), camel-core (profiles, walker, admission,
`BuilderStep::Classified`, language-registry declarations), camel-bean
(-additive `*_classified` bean registration), camel-dsl (lowerings, tests),
camel-builder (classified builders), camel-bundles / camel-cli /
camel-integration-test (compile-fix arms only), camel-processor (assertion
updates if lowerings it tests become `Classified`).

## Architecture boundaries

No new crate edges: camel-api gains no dependencies; camel-core → camel-api
is the existing direction (hexagonal test stays green). Domain/ports import
rules respected (`DomainError` carries the api type in `domain/error.rs`,
outside the two pinned no-import files). Load-time only: no per-exchange work;
`native()` adds no checks that reject. Data/control plane untouched.
Contract-crates lint: new public camel-api enums carry `#[non_exhaustive]`.
Terminology: ADR-0103 §9; CONTEXT-MAP Key Terms gains Host capability /
Host profile entries; ADR-0103 joins the decision list.

## Phases

### Phase 1: camel-api vocabulary
- **Goal:** the words, the classified-processor type, the typed error.
- **Dependencies:** none.
- **Externally-visible:** `camel_api::host_capability::*`,
  `CamelError::HostCapability`, crate-root re-exports.
- **Deliverable:** camel-api compiles and tests green alone.
- **Exit-criteria:** `cargo test -p camel-api` green; ordinal/ALL test;
  union/absorption tests; error classified `host_capability`;
  `cargo xtask lint-non-exhaustive` green.

### Phase 2a: profiles and the pure walker
- **Goal:** `HostProfile`, walker, `BuilderStep::Classified`, downstream arms.
- **Dependencies:** Phase 1.
- **Externally-visible:** `camel_core::host_profile::*`,
  `BuilderStep::Classified`.
- **Deliverable:** pure validation functions; no admission wiring.
- **Exit-criteria:** the named-extension lookup signature lands here (the
  checker takes `&dyn NamedExtensions`; unit tests use an empty lookup that
  answers `Unknown`, while the collector still emits `Named(kind, name)`
  needs — the walker stays pure); `cargo test -p camel-core -p camel-builder -p camel-bundles -p camel-dsl -p camel-integration-test` green; walker
  compiles with no catch-all arm; ported spike walker/profile tests pass
  (adapted to the lookup parameter); camel-cli flavor lane
  (`cargo test -p camel-cli --no-default-features --features flavor-regular,exec`) green (its `BuilderStep` matches gained arms).

### Phase 2b: admission wiring
- **Goal:** first adapter — registration and compilation reject, typed through
  `DomainError`; context builder installs the profile.
- **Dependencies:** Phase 2a.
- **Externally-visible:** `CamelContextBuilder::host_profile`,
  `DomainError::HostCapability`.
- **Interim posture:** with no carriers yet (phase 3b), extension points
  whose carrier does not exist default to `Unknown` and a restricted profile
  rejects them — fail-closed, and the normative end state for unclassified
  code. This default does not discard declarations that already exist:
  `ClassifiedProcessor` requirements still apply. Programmatic splitter
  expressions stay `Unknown` through 2b — the bound claim arrives with
  `SplitterConfig` in phase 3a. The named-extension lookup is wired from the
  context's registries; from 2b it already preserves engine classification
  for actual engine-provided built-in language entries (a test: an expression
  in engine-provided `rhai` yields the `BlockingExecution` need), while
  custom registrations have no declarations until phase 3b's records exist
  and resolve to `Unknown`; the lookup resolves at admission
  time from the live registries — a hot-reload prepare reads the live
  registry, never a cached table.
- **Exit-criteria:** a test per admission path (registration, compilation,
  hot-reload prepare, dry-run) that fails when its check is removed; the
  registration port preserves the variant typed (a test that removes the
  typed carrying fails); native passes host admission for every route;
  hexagonal boundary test green.

### Phase 3a: built-in classification
- **Goal:** DSL/builder lowerings classify; `SplitterConfig` claim binding.
- **Dependencies:** Phase 2b.
- **Exit-criteria:** parity tests over routes representable on all compared
  surfaces — fixtures `aggregate_shared_state` (a `SharedState`-needing
  aggregate route authored on YAML, JSON, canonical v2 and the Rust builder),
  `scheme_separation` (`http:` consumer + `http:` producer; asserts exactly
  one violation, the mapped `HostRequirement::Component(scheme)` at the
  producer location, kind `NotConfigured`, and no capability violations), and
  `literal_lowering_accepted` (a set_body literal route on YAML and the Rust
  builder lowers to `BuilderStep::Classified` and passes host admission on a
  restricted profile that provides no capabilities but allows the route's
  `from` scheme — its success assertion is separate from the rejection
  fixtures) — asserting the same `HostCapabilityError` (route id +
  capability) at the named entry points: `add_route_definition`, direct
  compilation, hot-reload prepare, dry-run; canonical-v2 rejections and
  non-host errors unchanged, including the canonical path still rejecting a
  route-local error handler; protobuf marshal/unmarshal stay `Unknown`
  (explicit exception to the pure-lowering rule, assigned to this phase);
  enrichment fixtures: a poll-enrich resource is checked against the consumer
  list (producer-only access rejected) while an enrich resource is checked
  against the producer list, each asserted separately; with the relevant
  schemes allowed and `AsyncSleep` unprovided, plain `Enrich` passes host
  admission (no timer) and omitted-timeout `PollEnrich` reports `AsyncSleep`
  at the poll step;
  claim-lapse test for `SplitterConfig`; ~25 DSL assertions updated;
  clippy/lints green. Handler-declaration parity is closed in phase 3b, not
  here. (The registered-custom-language-declaration fixture moved to 3b —
  the declaration API lands there.)

### Phase 3b: extension-point carriers
- **Goal:** beans, custom languages, strategies, layers, error-handler
  matchers, security declarations, and the global-error-handler carrier.
- **Dependencies:** Phase 3a.
- **Registry records (e_opus ruling, option b):** declarations for
  registry-resolved extensions live in the registry entry with the object;
  additive `*_classified` registration methods record a declaration
  (`register_classified(name, obj, reqs)` in `camel-bean`'s registry,
  likewise for the language registry in `camel-core`), plain registration
  records `Unknown`, and the profile holds no name-keyed
  table (`HostProfile::classify_extension` is not ported). Registry facts
  that shape the fixtures: `BeanRegistry::register` returns `DuplicateName`
  and `register_language` returns `AlreadyRegistered` — there is no in-place
  replacement; "replacing the object" means a new registry (fresh context or
  hot-reload rebuild). Named enrichment strategies are a fixed built-in set
  with no registry — engine-classified (both fixed names need nothing);
  unknown strategy names keep the existing configuration error and never
  become host-capability violations.
- **Exit-criteria:** every row of the normative carrier table in
  `specs/host-capability-contracts/spec.md` (extension-point classification
  rule) has a passing test or an explicit `Unknown` rejection; the binding
  fixture passes — the SAME `HostProfile` value installed in two contexts,
  context 1 `register_classified("foo", A, Declared(empty))`, context 2 plain
  `register("foo", B)`: accepted on 1, rejected on 2 (proves the declaration
  follows the registry entry, and fails under any name-keyed lookup); plus
  the case "a bean unregistered at admission time is `Unknown`" (rejected);
  the global-handler replacement test passes — after `set_error_handler`
  installs a new handler without a new declaration, a route relying on the
  global handler is rejected (the old declaration lapsed); the combined
  local+inherited-violation rejection test passes; handler parity joins the
  parity fixtures (route-local handlers on YAML/JSON/Rust; canonical still
  rejects them as today); a hot-reload prepare against a rebuilt registry
  does not inherit a stale declaration; the registered-custom-language
  fixture passes — a custom entry registered under a built-in spelling (the
  built-in feature disabled) is classified by its own declaration, never by
  the spelling; `camel-bean` phase lane
  (`cargo test -p camel-bean`) green, and the implementation plan adds
  `camel-bean | local | cargo test -p camel-bean` to AGENTS.md
  `## COMPONENT LANES`.

## Alternatives considered

Rejected per ADR-0103: inference from compiled pipelines; a requirements field
on `OpaqueProcessor`; side tables keyed by step index; vocabulary in
camel-core; default "needs nothing"; deny-list restricted profiles; one state
capability; reusing security-capability vocabulary. Splitting the change was
considered and rejected: 8 requirements fit one change; the mission fixes the
phase table.
