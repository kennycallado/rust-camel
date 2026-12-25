# Tasks: idempotent-clock-capability

Single phase. Every new symbol below is introduced by the task that names it
first; references to existing code (`NamedRegistry`, `ResolvedExtension`,
`ExtensionKind`, `HostRequirements`, `validate_route_admission`,
`RedbIdempotentRepository`, `MemoryIdempotentRepository`,
`JournalDurability`) are verified against the tree at 8dbbe2c9a + 939a19abb.
bd: rc-clogm.

## camel-core (registry and context API)

### Task 1.1: Idempotent registry entries carry HostRequirements; additive classified registration

**Files:**
- `crates/camel-core/src/registry.rs` (modified)
- `crates/camel-core/src/context.rs` (modified)
- `crates/camel-core/src/context_builder.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified)

**Steps:**
1. In `registry.rs`, add `pub(crate) struct IdempotentRepositoryEntry` with
   `pub(crate) repository: std::sync::Arc<dyn camel_api::IdempotentRepository>`
   and `pub(crate) requirements: camel_api::HostRequirements`, plus
   constructors `IdempotentRepositoryEntry::unknown(repo)` (requirements =
   `HostRequirements::unknown()`) and
   `IdempotentRepositoryEntry::classified(repo, requirements)`.
2. Retype the aliases: `pub(crate) type IdempotentRegistry =
   NamedRegistry<IdempotentRepositoryEntry>` and
   `SharedIdempotentRegistry = Arc<IdempotentRegistry>` (registry.rs:113-122).
3. Add `impl NamedRegistry<IdempotentRepositoryEntry>` helpers in
   `registry.rs`: `repository(&self, name) -> Option<Arc<dyn
   IdempotentRepository>>` (maps `get` through the entry),
   `declared_requirements(&self, name) -> HostRequirements` (returns
   `HostRequirements::unknown()` when the name is absent), and
   `register_classified(&self, name: impl Into<String>, repository: Arc<dyn
   camel_api::IdempotentRepository>, requirements: HostRequirements) ->
   Result<(), RegistryError>` (same check-then-insert contract as
   `NamedRegistry::register` — an `AlreadyRegistered` error must not touch
   the map).
4. In `context.rs`, keep `register_idempotent_repository(name, repo)`
   (context.rs:1060) public with the same signature and error; its body now
   wraps the repo as `Arc::new(IdempotentRepositoryEntry::unknown(repo))` and
   calls `register`. Add `pub fn
   register_idempotent_repository_classified(name, repo, requirements:
   HostRequirements) -> Result<(), RegistryError>` mirroring it and calling
   the step-3 helper `self.idempotent_repositories.register_classified(name,
   repo, requirements)` (doc comment states: plain registration records
   `Unknown`; a restricted profile rejects routes bound to an undeclared
   entry as unclassified).
5. Keep `idempotent_repository(name)` (context.rs:1069) returning
   `Option<Arc<dyn IdempotentRepository>>` via the new `repository` helper —
   the public retrieval API does not change.
6. Fix the compile site `ctx.idempotent_repositories.get(&repository)`
   (step_compilers/core.rs:131-138) to fetch the entry (`Arc<IdempotentRepositoryEntry>`)
   and clone `entry.repository` (never move the field out of the `Arc`).
   Register the builder's default `memory` repository in
   context_builder.rs:339 with
   `Arc::new(IdempotentRepositoryEntry::unknown(memory))` (Task 4.1 upgrades
   it to a classified entry). Update the local test registries in
   step_compilers/core.rs:1023-1028 and 1110-1122 to register
   `Arc::new(IdempotentRepositoryEntry::unknown(repo))` through the entry
   constructors.

**Tests:** (in `registry.rs` `#[cfg(test)] mod tests`; add the module if absent.
`NamedRegistry<IdempotentRepositoryEntry>::register` takes `Arc<IdempotentRepositoryEntry>`,
so plain-path tests wrap the double: `Arc::new(IdempotentRepositoryEntry::unknown(repo))`)
- `plain_registration_records_unknown_requirements`: empty registry →
  `register("store", Arc::new(IdempotentRepositoryEntry::unknown(repo)))` →
  `declared_requirements("store")` is `HostRequirements::Unknown` and
  `repository("store")` returns the same repo instance.
- `classified_registration_records_declared_requirements`: empty registry →
  `register_classified("store", repo, HostRequirements::of([MonotonicClock,
  SharedState]))` → `declared_requirements("store")` equals that declared
  set.
- `duplicate_registration_preserves_original_object_and_declaration`:
  classified registration of `store` via `register_classified("store", repo,
  declared_set)` → second registration (classified, different requirements)
  returns `Err(RegistryError::AlreadyRegistered)` →
  `declared_requirements("store")` still returns the FIRST declared set and
  `repository("store")` still the first object.
- Test double: a local `RecordingRepo` implementing the 9-method
  `camel_api::IdempotentRepository` trait (`name`, `contains`, `add`,
  `remove`, `clear`, `claim`, `take_over`, `commit`, `release` — signatures
  at crates/camel-api/src/idempotent.rs:164-220).

**Acceptance:**
- `cargo test -p camel-core --lib registry` passes.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- No new `unwrap()`/`expect()` outside the existing `// allow-unwrap` sites
  (`cargo xtask lint-unwrap` exits 0).

- [x] 1.1

## camel-core (admission seam)

### Task 2.1: ExtensionKind::IdempotentRepository resolves through a live registry handle

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified)
- `crates/camel-core/src/context.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)

**Steps:**
1. Add variant `IdempotentRepository` to `ExtensionKind`
   (host_profile.rs:45-53) with `label()` arm returning `"idempotent
   repository"` (the enum is `#[non_exhaustive]`; `label()`'s match is
   compiler-forced to grow an arm).
2. `RegistryExtensions` (host_profile.rs:134-158) gains a private field
   `idempotent: Arc<std::sync::RwLock<crate::SharedIdempotentRegistry>>`
   initialised in `RegistryExtensions::new` with
   `Arc::new(std::sync::RwLock::new(Arc::new(crate::IdempotentRegistry::new())))`
   — the constructor signature stays `(languages, beans)`. The
   `Arc<RwLock<..>>` cell is required so `#[derive(Clone)]` shares it:
   documented invariant is live handles, never a snapshot (a cloned lookup
   observes later swaps).
3. Add `pub(crate) fn set_idempotent_repositories(&self, repositories:
   crate::SharedIdempotentRegistry)` on `RegistryExtensions` that swaps the
   cell contents under the write lock; no panic on poison, and a poisoned
   read resolves to `ResolvedExtension::Unresolved`, mirroring the bean arm's
   fail-closed lock handling at host_profile.rs:181-190.
4. Add a shared helper `pub(crate) fn resolve_idempotent_entry(repositories:
   &crate::SharedIdempotentRegistry, name: &str) -> ResolvedExtension` in
   `host_profile.rs`: look up `repositories.get(name)`, return
   `ResolvedExtension::Registered(entry.requirements.clone())` when present
   and `ResolvedExtension::Unresolved` when absent. Add an explicit
   `ExtensionKind::IdempotentRepository => ResolvedExtension::Unresolved` arm
   to `resolve_named_extension` (host_profile.rs:165-175) — it holds no
   repository registry, so return `Unresolved` defensively. Both
   `impl NamedExtensions` lookups dispatch `ExtensionKind::IdempotentRepository`
   FIRST to `resolve_idempotent_entry`: `RegistryExtensions::resolve`
   (host_profile.rs:155-159) reads its cell (poison → `Unresolved`) and
   passes the registry handle; `CamelContext::resolve` (context.rs:1174-1181)
   passes `&self.idempotent_repositories`; their `Bean`/`Language` arms keep
   delegating to `resolve_named_extension`. Update the doc comments at
   host_profile.rs:161-164 and context.rs:1176-1178 to cover bean, language
   and idempotent-repository lookups. The existing checker arm
   (host_profile.rs:1462-1496) then enforces the declared set per capability
   and rejects Unknown/Unresolved with no further change.
5. In `DefaultRouteController::set_idempotent_repositories`
   (route_controller.rs:332-337), assign `repositories` to
   `self.idempotent_repositories`, then call
   `self.extensions.set_idempotent_repositories(Arc::clone(&self.idempotent_repositories))`
   — the parameter is moved into the field, so clone the field — so the
   admission seam keeps the live-handle property across the build-time swap
   (the context_builder registers happen before the controller gets the
   populated Arc — context_builder.rs:332-344, 408).

**Tests:** (host_profile.rs `#[cfg(test)] mod tests`, using the existing
imports of `ExtensionKind`/`ResolvedExtension`)
- `idempotent_repository_kind_resolves_the_entry_declaration`: `RegistryExtensions::new`
  over empty language/bean handles → `set_idempotent_repositories` with a
  registry holding a classified `store` entry → `resolve(ExtensionKind::IdempotentRepository,
  "store")` returns `ResolvedExtension::Registered` of the declared set;
  `resolve(..., "absent")` returns `ResolvedExtension::Unresolved`.
- `plain_idempotent_registration_resolves_unknown`: same setup but the entry
  registered through the plain path → `resolve` returns
  `ResolvedExtension::Registered(HostRequirements::Unknown)`.
- `idempotent_handle_swap_after_construction_is_visible`: resolve `store`
  before the swap → `Unresolved`; register + swap afterwards → resolve
  returns the declaration (never a snapshot).
- `duplicate_idempotent_registration_resolves_first_declaration`: register
  classified `store` with `HostRequirements::of([MonotonicClock, SharedState])`,
  then attempt a second registration under `store` with different
  requirements → `Err(RegistryError::AlreadyRegistered)`; afterwards
  `resolve(ExtensionKind::IdempotentRepository, "store")` still returns
  `ResolvedExtension::Registered` of the first declared set.

**Acceptance:**
- `cargo test -p camel-core --lib host_profile` passes.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.

- [x] 2.1

## camel-core (the walk)

### Task 3.1: The walk declares the idempotent consumer's real needs

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified)

**Steps:**
1. Rewrite the `BuilderStep::IdempotentConsumer` arm
   (host_profile.rs:1151-1162): delete the
   `self.cap(..., HostCapability::SharedState, "seen-key repository")` call;
   when `eager` is true call `self.cap(at, "idempotent_consumer",
   HostCapability::MonotonicClock, "abandoned-token takeover deadlines")`;
   call `self.named(at, "idempotent_consumer",
   ExtensionKind::IdempotentRepository, repository, None)`; keep the
   `self.expression(at, "idempotent_consumer", expression)` and
   `self.steps(steps, ...)` calls unchanged. The match stays exhaustive (no
   `_` arm added).

**Tests:** (host_profile.rs `#[cfg(test)] mod tests`, `needs_for` helper at
host_profile.rs:2035, `at` helper at host_profile.rs:2039, `NoExtensions`
seam — a walk-only test needs no registry. `needs_for` always includes the
ingress `Consumer` need at `"from"`, and the key expression adds a named
`Language` need at the idempotent location (host_profile.rs:620-627,
1345-1347), so each assertion filters by the idempotent step location.)
- `eager_idempotent_consumer_needs_monotonic_clock_and_the_named_repository`:
  `needs_for(vec![BuilderStep::IdempotentConsumer { repository:
  "memory".into(), expression: LanguageExpressionDef { language: "simple".into(),
  source: "${header.id}".into() }, steps: vec![], eager: true,
  remove_on_failure: false, on_missing_key: camel_processor::OnMissingKey::Fail,
  namespace: None, reservation_ttl: None }])` → `at(&needs,
  "steps[0].idempotent_consumer")` contains:
  `NeedKind::Named { kind: ExtensionKind::Language, name: "simple", source:
  Some("${header.id}") }` (key expression), `NeedKind::Named { kind:
  ExtensionKind::IdempotentRepository, name: "memory", source: None }`, and
  `NeedKind::Capability(HostCapability::MonotonicClock)` with `needed_for ==
  "abandoned-token takeover deadlines"`; the idempotent location has no
  `Capability(SharedState)`.
- `lazy_idempotent_consumer_claims_only_the_named_repository`: same step with
  `eager: false` → `at(&needs, "steps[0].idempotent_consumer")` is exactly
  the two named needs (`Language` `"simple"` + `IdempotentRepository`
  `"memory"`) and has no `NeedKind::Capability(_)` at that location (no
  `MonotonicClock`, no `SharedState`).

**Acceptance:**
- `cargo test -p camel-core --lib host_profile` passes.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
  passes (the AGENTS.md camel-core lane — the walk is inside the hexagonal
  boundary).

- [x] 3.1

## Registration sites and docs

### Task 4.1: Classify the built-in registrations; document the carrier

**Files:**
- `crates/camel-core/src/context_builder.rs` (modified)
- `crates/camel-config/src/context_ext.rs` (modified)
- `crates/camel-core/CONTEXT.md` (modified)

**Steps:**
1. context_builder.rs:332-344: upgrade the Task 1.1
   `IdempotentRepositoryEntry::unknown` registration of `memory` to
   `IdempotentRepositoryEntry::classified` with
   `HostRequirements::of([HostCapability::MonotonicClock,
   HostCapability::SharedState])` (keep the existing `// allow-unwrap`
   comment on the expect).
2. camel-config context_ext.rs `idempotent_repo` arms (context_ext.rs:643-675):
   the `redb` arm registers through `register_idempotent_repository_classified`
   with `HostRequirements::of([HostCapability::WallClock,
   HostCapability::SharedState])`; the `redis` arm registers through the same
   classified call with a private helper
   `fn redis_idempotent_requirements() -> HostRequirements` returning
   `HostRequirements::of([HostCapability::SharedState])` (no host clock —
   claim expiry is server-side `PX`, ADR-0105 decision 2), and the real arm
   calls that helper rather than rebuilding the set inline. Both arms keep
   building the repository objects exactly as today and keep the
   `idempotent_repo_name` naming (context_ext.rs:208).
3. camel-core/CONTEXT.md "Host profile / host admission" (CONTEXT.md:139-152):
   extend the sentence at CONTEXT.md:146-148 — named extension points are
   beans, language entries AND named idempotent repositories; state that an
   idempotent repository entry is the repository object plus its
   `HostRequirements`, that plain `register_idempotent_repository` records
   `Unknown`, that `register_idempotent_repository_classified` records the
   declaration with the object (builder's default `memory` declares
   `MonotonicClock` + `SharedState`; config-registered `redb` declares
   `WallClock` + `SharedState`; `redis` declares `SharedState`), and that
   duplicate registration preserves the original object and declaration.

**Tests:**
- `builder_registers_default_memory_idempotent_repository` (existing,
  context_builder.rs:519) still passes unchanged (retrieval API is
  untouched).
- `idempotent_repo_name_defaults_and_override` (existing, context_ext.rs:2398)
  still passes unchanged.
- `idempotent_repo_redb_config_build_registers_by_name` (new, camel-config
  tests module at context_ext.rs:2349): build a `CamelConfig` with
  `[default.idempotent_repo] backend = "redb"` and a temp-file path, call
  `CamelConfig::configure_context(&config).await` (the path that reaches the
  `idempotent_repo` arm at context_ext.rs:643-675) → assert
  `ctx.idempotent_repository(<configured name>)` is `Some` and assert the
  public lookup `NamedExtensions::resolve(&ctx,
  ExtensionKind::IdempotentRepository, <configured name>)` (imports:
  `camel_core::{ExtensionKind, NamedExtensions, ResolvedExtension}` plus
  `camel_api::{HostCapability, HostRequirements}`) returns
  `ResolvedExtension::Registered(HostRequirements::of([HostCapability::WallClock,
  HostCapability::SharedState]))`.
- `redis_idempotent_requirements_declares_shared_state_only` (new, same
  camel-config tests module): call `redis_idempotent_requirements()` and
  assert it equals `HostRequirements::of([HostCapability::SharedState])`
  without connecting to Redis; this pins the exact declaration set the real
  redis arm passes through the classified registration.

**Acceptance:**
- `cargo test -p camel-core --lib` and `cargo test -p camel-config` pass —
  `cargo test -p camel-config` is the crate's AGENTS.md COMPONENT LANES row
  and MUST be green before done.
- `cargo clippy -p camel-config --all-targets -- -D warnings` exits 0.

- [x] 4.1

## Admission behaviour (the spec scenarios)

### Task 5.1: Eager/lazy clock rejections and admits, end to end

**Files:**
- `crates/camel-core/tests/admission_paths_test.rs` (modified)
- `crates/camel-core/tests/idempotent_clock_admission_test.rs` (new)

**Steps:**
1. In `admission_paths_test.rs`, add a `restricted_shared_state()` profile
   helper (the `restricted_t()` pattern at admission_paths_test.rs:39-43 plus
   `.provides(HostCapability::SharedState)`) and an `eager_idem_route()`
   helper building `RouteDefinition::new("direct:in", vec![
   BuilderStep::IdempotentConsumer { repository: "memory".to_string(),
   expression: LanguageExpressionDef { language: "simple".to_string(),
   source: "${header.id}".to_string() }, steps: vec![], eager: true,
   remove_on_failure: false, on_missing_key:
   camel_processor::OnMissingKey::Fail, namespace: None, reservation_ttl:
   Some("30s".to_string()) } ]).with_route_id("idem-route")` — the builder
   registers the default `memory` repository, so the only violation is the
   clock.
2. In the same file, add these four named seam tests mirroring the throttle
   harness (registration admission_paths_test.rs:106-119, hot-reload prepare
   122-152, compilation 155-167, dry run 170-193):
   - `registration_rejects_eager_idempotent_route_without_monotonic_clock`
   - `hot_reload_prepare_rejects_eager_idempotent_route_without_monotonic_clock`
   - `compilation_rejects_eager_idempotent_route_without_monotonic_clock`
   - `dry_run_rejects_eager_idempotent_route_without_monotonic_clock`
   Each asserts the typed `CamelError::HostCapability` whose violations
   include `HostRequirement::Capability(HostCapability::MonotonicClock)` at
   location `steps[0].idempotent_consumer` with `needed_for ==
   "abandoned-token takeover deadlines"`; the profile name is `"shared-state"`
   (whatever `restricted_shared_state()` names it — assert the field equals
   that).
3. Create `idempotent_clock_admission_test.rs` with its own local
   `restricted_shared_state()`, `eager_idem_route()`, `lazy_idem_route()`
   route/profile helpers, a local `build_profiled(profile)` helper (copy the
   capture pattern from admission_paths_test.rs:64-83), and a local
   `RecordingRepo` test double implementing `camel_api::IdempotentRepository`
   (helpers in `admission_paths_test.rs` are private to that separate
   integration-test crate and inaccessible), then these tests:
   - `native_profile_admits_eager_idempotent_route` — `HostProfile::native()`
     → `add_route_definition(eager_idem_route())` returns Ok.
   - `eager_memory_route_on_all_but_wall_profile_admits` — profile provides
     every capability except `WallClock` (build by iterating
     `HostCapability::ALL`) → Ok.
   - `lazy_memory_route_rejected_without_monotonic_clock` — shared-state-only
     profile, lazy route (`eager: false`) against the default `memory`
     entry → typed rejection naming `MonotonicClock`.
   - `lazy_redb_route_rejects_without_wall_clock_and_admits_without_monotonic_clock`
     — two contexts: register `camel_core::RedbIdempotentRepository::new`
     (name `"redb"`, temp-file path, `camel_core::JournalDurability::Immediate`,
     awaited) via `register_idempotent_repository_classified` with
     `HostRequirements::of([WallClock, SharedState])`; a restricted profile
     providing `SharedState` + `MonotonicClock` (not `WallClock`) rejects the
     lazy route naming `WallClock`; a profile providing `SharedState` +
     `WallClock` (not `MonotonicClock`) admits it.
   - `lazy_redis_declared_route_admits_without_any_clock` — register a
     `RecordingRepo` under `"redis"` classified
     `[SharedState]` (the Redis entry's real declaration; admission reads
     declarations, and the real `RedisIdempotentRepository` needs a live
     server — `connect` at
     crates/services/camel-redis-repo/src/idempotent_repo.rs:85 — so the
     double stands in for the object) → lazy route on a shared-state-only
     profile returns Ok.
   - `eager_redis_declared_route_still_rejects_without_monotonic_clock` —
     same registration, `eager: true` → typed rejection naming
     `MonotonicClock` (the step-level need).
   - `accepting_unclassified_waives_the_repository_unknown_but_not_the_eager_clock` —
     shared-state-only profile with `.accepting_unclassified()`, a
     plain-registered (undeclared) repo, eager route → rejected naming
     `MonotonicClock`; the same shape with `eager: false` → Ok (the Unknown
     entry need is the only one and it is waived).
   - `same_name_classified_admits_undeclared_rejects` — two contexts under
     the same restricted profile providing `SharedState` + `MonotonicClock`:
     context 1 registers `"store"` classified
     `[MonotonicClock, SharedState]`, context 2 registers `"store"` plainly;
     the same lazy route passes in context 1 and is rejected as unclassified
     in context 2 (violation names `Unclassified` with
     `idempotent repository 'store'` in the rendered text via
     `kind.label()`).
4. Every new test in both files must fail first: before Task 1.1-3.1 land the
   file does not compile (`register_idempotent_repository_classified` does
   not exist). Once the API compiles, prove behavioural RED by temporarily
   restoring the old `BuilderStep::IdempotentConsumer` walk arm
   (host_profile.rs:1151-1162) and running the rejection scenarios (they must
   fail because the old walk declares SharedState, not MonotonicClock); then
   restore the new walk arm and prove GREEN. Record `expected: compile error
   / behavioural fail / pass` accordingly in the PR description; the
   blessed-spec scenarios are the contract.

**Tests:** as listed in step 3 — each entry is the executable spec
(name/setup in the step text; act = `add_route_definition` or
`compile_route_definition`; assert = exact typed variant, capability,
location, `needed_for` as stated).

**Acceptance:**
- `cargo test -p camel-core --test admission_paths_test --test
  idempotent_clock_admission_test` passes.
- `openspec validate idempotent-clock-capability --type change --json` still
  reports `valid: true` (no spec drift edits).

- [x] 5.1

## Gates and lanes

### Task 6.1: Quality gates, integration lanes, bless-hash clean

**Files:**
- none (verification only; fix-ups land in the files tasks 1.1-5.1 already own)

**Steps:**
1. `cargo fmt --check --all`.
2. `cargo clippy --workspace --all-features --exclude camel-cli --exclude
   camel-component-kafka --exclude security-keycloak --exclude
   security-wasm-policy --all-targets -- -D warnings` (AGENTS.md clippy gate,
   camel-core and camel-config are in this sweep).
3. `cargo xtask lint-unwrap` and `cargo xtask lint-missing-docs-ratchet` and
   `cargo xtask lint-non-exhaustive` and `cargo xtask lint-doc-links` —
   exit 0 each (new public API on `CamelContext` carries doc comments with
   `# Errors` sections; `ExtensionKind` stays `#[non_exhaustive]`).
4. Lanes for the touched crates (AGENTS.md COMPONENT LANES): `cargo test -p
   camel-config` (camel-config row), `cargo test -p camel-core --test
   hexagonal_architecture_boundaries_test` (camel-core row), `cargo test -p
   camel-core --lib --features test-support`, and `cargo test -p camel-test
   --features integration-sql --test sql_deadline_ordering`.
5. `cargo xtask schema --check` — the change adds no DSL keys
   (`reservation_ttl` and the idempotent schema are untouched), so the schema
   gate must pass without edits.

**Tests:** none new — this task runs the suites above and records their
exit codes in the PR description.

**Acceptance:**
- Every command in steps 1-5 exits 0.
- `bash scripts/bless-hash.sh openspec/changes/idempotent-clock-capability`
  (run from the repo root) reproduces the blessed hash's artifact set — no
  file outside `tasks.md` changed after the bless.

- [x] 6.1
