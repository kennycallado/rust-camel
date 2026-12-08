# Tasks: host-capability-contracts

Environment for every cargo command in every task:
`export CARGO_TARGET_DIR=/home/shared/tmp/host-capability-contracts/target TMPDIR=/tmp` (bd rc-kmst9; disk is tight — prefer `cargo check`/crate-scoped runs; never build in the main checkout).

Spec citation keys: `SPEC` = `specs/host-capability-contracts/spec.md`, `CB` = `specs/canonical-builder/spec.md` (both under `openspec/changes/host-capability-contracts/`). Spike reference: `git -C /home/kenny/dev/rust-camel show spike/cf-workers-p3:<path>` — read, never merge.

## Phase 1: camel-api vocabulary

### Task 1.1: host_capability vocabulary module

**Files:**
- `crates/camel-api/src/host_capability.rs` (new)
- `crates/camel-api/src/lib.rs` (modified)

**Steps:**
1. Create `host_capability.rs` with module doc (vocabulary only: words, not routes/hosts; Unknown-vs-none distinction).
2. `#[non_exhaustive] pub enum HostCapability` — exactly 13 variants in order: MonotonicClock, WallClock, AsyncSleep, ParallelBranches, DetachedTasks, BackgroundTasks, BlockingExecution, InstanceLocalState, SharedState, DurableState, OutOfProcess, Transactions, DynamicDispatch; each with a doc comment (spike capability.rs:15-52 is the wording source). `impl HostCapability { pub const ALL: &'static [HostCapability] = &[...]; }` pinned in declaration order.
3. `#[non_exhaustive] pub enum HostRequirements { #[default] Unknown, Declared(BTreeSet<HostCapability>) }` with `unknown()`, `none()`, `of(impl IntoIterator<Item=HostCapability>)`, `is_unknown()`, `capabilities() -> Option<&BTreeSet<HostCapability>>`, `union(&self, &self) -> Self` (Unknown absorbs; Declared∪Declared merges).
4. `#[non_exhaustive] pub enum HostRequirement { Capability(HostCapability), Component(String), Unclassified(String) }`.
5. `#[non_exhaustive] pub enum Unavailability { AbsentFromTarget, AbsentFromBackend, NotConfigured, GuaranteeNotPreserved }` with `Display` (spike wording: "absent from the compilation target", "absent from the execution backend", "not configured for this deployment", "guarantee not preserved").
6. `pub struct HostCapabilityViolation { pub route_id: String, pub location: String, pub requirement: HostRequirement, pub kind: Unavailability, pub reason: String, pub needed_for: &'static str }` (every field explicitly `pub` — camel-core constructs it and cross-crate tests inspect it; `PartialEq, Eq, Clone, Debug`) with `Display`: `route '<id>' at <loc>: <needed_for> needs host capability|component '<x>'|a classification of <x> (<kind>): <reason>` — the text names "host capability".
7. `pub struct HostCapabilityError { pub profile: String, pub violations: Vec<HostCapabilityViolation> }` (PUBLIC fields — camel-core's checker constructs it and integration tests assert every field, mirroring the violation type's public fields) with `Display` `route rejected by host profile '<profile>' (N violation(s))` + one indented `  - <violation>` per violation; `impl std::error::Error`; derives `Debug, Clone, PartialEq, Eq` (required by `DomainError::HostCapability` in 2b.1); same derives on the violation type.
8. Register in lib.rs: `pub mod host_capability;` (alphabetical, between `health` and `http_error_mapping`) and crate-root re-exports of the SIX public items of this task (`HostCapability`, `HostRequirements`, `HostRequirement`, `Unavailability`, `HostCapabilityViolation`, `HostCapabilityError`). `ClassifiedProcessor` joins the re-exports in 1.2 as the seventh.

**Tests:** (in `mod tests` at the bottom of host_capability.rs)
- `all_matches_the_declaration_order`: exhaustive `fn ordinal(HostCapability) -> usize` match + `const VARIANT_COUNT: usize = 13` → assert `ALL.len() == VARIANT_COUNT` and `ordinal(ALL[i]) == i` for every i. Expected: fails to compile if a variant is added without an ordinal (this is the pin).
- `unknown_is_not_declared_empty`: `unknown() != none()`; `HostRequirements::default().is_unknown()`; `none().capabilities() == Some(empty)`. Expected: pass.
- `union_is_absorbed_by_unknown`: Declared∪Declared merges; Declared∪Unknown, Unknown∪Declared, Unknown∪none all `is_unknown()`. Expected: pass.
- `violation_display_names_host_capability`: build a violation with `HostRequirement::Capability(AsyncSleep)` → `to_string()` contains "host capability" and the needed_for and kind text. Expected: pass.
- `error_display_names_host_profile`: error with profile "worker" and one violation → `to_string()` starts with "route rejected by host profile 'worker'" and lists the violation. Expected: pass.

**Acceptance:**
- `cargo test -p camel-api` exit 0; `cargo clippy -p camel-api --all-targets -- -D warnings` exit 0; `cargo xtask lint-non-exhaustive` exit 0; `cargo xtask lint-unwrap` exit 0; `cargo fmt --check --all` exit 0 (run all with the task env).

- [x] 1.1

### Task 1.2: ClassifiedProcessor + CamelError::HostCapability

**Files:**
- `crates/camel-api/src/host_capability.rs` (modified)
- `crates/camel-api/src/processor.rs` (modified — re-export only if needed)
- `crates/camel-api/src/error.rs` (modified)
- `crates/camel-api/src/lib.rs` (modified — re-export)

**Steps:**
1. In host_capability.rs add `pub struct ClassifiedProcessor { processor: BoxProcessor, requirements: HostRequirements }` (`Clone`, manual `Debug` printing `BoxProcessor(..) needs {requirements:?}`): `new(BoxProcessor, HostRequirements)`, `pure(BoxProcessor)` (declared empty), `requirements() -> &HostRequirements`, `processor() -> &BoxProcessor`, `into_inner() -> BoxProcessor`. Spike processor.rs:87-131 is the shape source (import `BoxProcessor` from `crate::processor`).
2. In error.rs add variant `HostCapability(#[from] HostCapabilityError)` to `CamelError` with `#[error(transparent)]` (mirror the `Transaction`/`UserMetric` pattern at error.rs:464-475).
3. Add the exhaustive-method arms: `classify()` → `"host_capability"` (error.rs:625-659, lowercase classifier string like "transaction"); `variant_name()` → the Rust-variant convention used by the neighbours in error.rs:672-707 (check `Transaction`'s arm and mirror it exactly); manual `Clone` impl arm (error.rs:520+).
4. Re-export `ClassifiedProcessor` at the crate root (seventh re-export of the module).

**Tests:** (error.rs `#[cfg(test)]` or host_capability.rs tests)
- `classified_processor_carries_requirements`: `ClassifiedProcessor::pure(box)` has `requirements() == HostRequirements::none()`; `new(box, of([AsyncSleep]))` reports the set. Expected: pass.
- `host_capability_error_is_classified`: build `CamelError::HostCapability(err)` → `classify() == "host_capability"`, `variant_name()` matches the neighbours' Rust-variant convention. Expected: pass.
- `camel_error_from_host_capability_error`: `let e: CamelError = err.into();` matches the variant and `e.classify() == "host_capability"`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-api` exit 0; `cargo clippy -p camel-api --all-targets -- -D warnings` exit 0; `cargo xtask lint-non-exhaustive` exit 0; `cargo fmt --check --all` exit 0.

- [x] 1.2

## Phase 2a: host_profile, the pure walker, BuilderStep::Classified

### Task 2a.1: HostProfile and the named-extension lookup

**Files:**
- `crates/camel-core/src/host_profile.rs` (new)
- `crates/camel-core/src/lib.rs` (modified)

**Steps:**
1. `#[non_exhaustive] pub enum ExtensionKind { Bean, Language }` with `fn label(self) -> &'static str` ("bean"/"language") (spike route_capability.rs:62-82; the spike's `Strategy` kind is NOT ported — strategies are engine built-ins per SPEC R6).
2. `pub enum ResolvedExtension { EngineBuiltIn(EngineLanguage), Registered(HostRequirements), Unresolved }` with `#[non_exhaustive] pub enum EngineLanguage { Simple, JsonPath, XPath, Rhai, JavaScript, MiniJinja }`.
3. `pub trait NamedExtensions: std::fmt::Debug + Send + Sync { fn resolve(&self, kind: ExtensionKind, name: &str) -> ResolvedExtension; }` plus a `pub struct NoExtensions;` implementing it with `Unresolved` for everything (the empty lookup used by 2a tests).
4. `pub struct HostProfile { name: String, inner: ProfileInner }` where `ProfileInner` is crate-private: Native or Restricted { provided: BTreeSet<HostCapability>, absent: BTreeMap<HostCapability, (Unavailability, String)>, accept_unclassified: bool, consumer_schemes: Option<BTreeSet<String>>, component_schemes: Option<BTreeSet<String>> }.
5. `HostProfile::native()` (name "native"; everything available, unclassified accepted, scheme lists None) and `HostProfile::restricted(name) -> RestrictedProfile` builder chain with `provides(HostCapability)`, `without(HostCapability, Unavailability, impl Into<String>)`, `accepting_instance_state()` (adds exactly InstanceLocalState), `accepting_unclassified()`, `with_consumer_schemes(impl IntoIterator<Item=impl Into<String>>)`, `with_component_schemes(...)`, and `From<RestrictedProfile> for HostProfile`. Native exposes none of these mutators. `impl Default for HostProfile` = native. `fn name(&self) -> &str`, `fn availability(&self, HostCapability) -> Result<(), (Unavailability, String)>` (spike route_capability.rs:97-150, 322-343, minus classify_extension/branch fields).
6. Register `pub mod host_profile;` in lib.rs with re-exports.

**Tests:** (host_profile.rs `mod tests`)
- `native_passes_host_admission_for_every_capability`: for every `HostCapability::ALL` element `availability(c).is_ok()`; plus `NoExtensions`-based check via 2a.5's checker once it exists (defer the route-level part). Expected: pass.
- `restricted_starts_providing_nothing_and_allowing_no_scheme`: restricted("t") → every capability in ALL unavailable; consumer/component scheme checks reject `http`. Expected: pass.
- `accepting_instance_state_adds_exactly_instance_local_state`: after `accepting_instance_state()`, InstanceLocalState available; SharedState and DurableState unavailable. Expected: pass (SPEC R7).
- `accepting_unclassified_is_recorded`: restricted then `accepting_unclassified()` → the flag flips (observable via the checker in 2a.5; here assert via accessor or through 2a.5 tests — keep an accessor `accepts_unclassified()` crate-visible). Expected: pass.
- `without_records_whose_limit_and_reason`: restricted.without(Transactions, NotConfigured, "no coordinator") → availability(Transactions) is Err((NotConfigured, "no coordinator")). Expected: pass.
- `a_newly_added_capability_is_not_granted_by_default`: iterate ALL against a bare restricted profile — none available (SPEC R1 scenario 2). Expected: pass.

**Acceptance:**
- `cargo test -p camel-core --lib host_profile` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0. Items not yet used by production code (any accessor or helper whose only caller is a later task, e.g. parts of the restricted chain unused before 2a.5's checker) are staged `#[cfg(test)]` (or behind the profile's own public API surface) so the NORMAL library build has no dead code — unit tests do NOT keep the lib build clean, and no `#[allow(dead_code)]` waivers are permitted.

- [x] 2a.1

### Task 2a.2: BuilderStep::Classified and every downstream arm

**Files:**
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified)
- `crates/camel-builder/src/lib.rs` (modified)
- `crates/camel-bundles/src/stream_collision.rs` (modified)
- `crates/camel-cli/src/commands/test/beans.rs` (modified)
- `crates/camel-integration-test/src/tier.rs` (modified)
- `crates/camel-dsl/tests/common/mod.rs` (modified)
- `crates/camel-dsl/tests/rest_form_e2e.rs`, `crates/camel-dsl/tests/rest_negotiation_e2e.rs`, `crates/camel-dsl/tests/rest_xml_e2e.rs` (modified)

**Steps:**
1. In route_definition.rs add variant `Classified(camel_api::ClassifiedProcessor)` after `Processor(OpaqueProcessor)` (line ~135) with the doc: classified sibling of Processor; Processor keeps meaning unknown. Check the Split `Debug` snapshot test (route_definition.rs:1636): derived Debug output for existing variants is unchanged by an added variant — update only if the snapshot actually moved.
2. `span_label` (~line 500): extend the `Self::Processor(_) | Self::Stop => None` group with `Self::Classified(_)`.
3. `to_uri_metadata` (~590) and `span_kind_hint` (~676): add `| Self::Classified(..)` to the group containing `Self::Processor(..)`.
4. `step_compilers/core.rs` (~42-51 `CoreCompiler`, fallback ~729): the `Processor(op) | Classified(cp)` or-pattern CANNOT compile (alternatives binding different names are illegal) — use two arms delegating to a shared helper taking an owned processor: `fn compile_wrapped(processor: BoxProcessor, ...) -> ...` (the existing `Processor` arm body, parameterised); `BuilderStep::Processor(op) => compile_wrapped(op.0, ...)`, `BuilderStep::Classified(cp) => compile_wrapped(cp.into_inner(), ...)` (`into_inner` from 1.2 gives the owned `BoxProcessor`). Same metadata for both arms — a classified step executes at runtime exactly like its wrapped processor.
5. camel-builder `canonical_step_name` (~1585): `BuilderStep::Processor(_) | BuilderStep::Classified(_) => "processor"`. `canonicalize_step` (~1341): add NO arm — `Classified` must fall into the existing `other =>` canonical-v2 rejection path; verify by test.
6. camel-bundles `steps_contain_stream_out` (~81): add `| BuilderStep::Classified(_)` to the leaf/processor group (not scanned, like Processor).
7. camel-cli `collect_from_steps` (~125): add `| BuilderStep::Classified(_)` to the leaf group.
8. camel-integration-test `walk_steps` (~138): add `| BuilderStep::Classified(_)` to the leaf group (no URI, no nested steps).
9. camel-dsl test drivers (`tests/common/mod.rs:355` `compile_step_for_drive` — `compile_header_step` gains no arm — and the three duplicated drivers in rest_form_e2e.rs:120, rest_negotiation_e2e.rs:144, rest_xml_e2e.rs:179): add arm `BuilderStep::Classified(cp) => ` performing exactly what the adjacent `BuilderStep::Processor(op)` arm does with `cp.processor()` substituted for `op.0` (read each driver's Processor arm and mirror it).
10. Commit convention (ADR-0090): this task's commit is a source break for external exhaustive matchers — use the `!:` marker in the subject and record the migration note (add one arm; `Processor` keeps meaning unknown) in the body.

**Tests:**
- `canonical_rejects_classified_step` (camel-builder tests): build a `RouteDefinition` containing `BuilderStep::Classified(ClassifiedProcessor::pure(box))` → `canonicalize_step` returns the canonical-v2 rejection `CamelError::RouteError` naming step `processor`. Setup: construct the step directly. Action: call `canonicalize_step`. Assert: error text contains "canonical v2 does not support step `processor`". Command: `cargo test -p camel-builder canonical_rejects_classified_step`. Expected: pass (this pins the fall-through arm choice).
- `classified_step_executes_at_runtime` (camel-core): a pipeline containing a Classified step driving a counting BoxProcessor executes the processor exactly once with the same outcome as the identical `Processor(OpaqueProcessor)` pipeline. Command: `cargo test -p camel-core --lib classified_step_executes_at_runtime`. Expected: pass (pins the step_compilers arm, not only canonical rejection).
- Existing suites compile and pass unchanged (no behavioral change intended by the arms).

**Acceptance:**
- `cargo test -p camel-core -p camel-builder -p camel-bundles -p camel-dsl -p camel-integration-test` exit 0; `cargo test -p camel-cli --no-default-features --features flavor-regular,exec` exit 0; `cargo clippy -p camel-core -p camel-builder -p camel-bundles -p camel-dsl -p camel-integration-test --all-targets -- -D warnings` exit 0 and the two camel-cli clippy variants from AGENTS.md run as exact commands — `cargo clippy -p camel-cli -- -D warnings` exit 0 and `cargo clippy -p camel-cli --no-default-features --features flavor-regular,exec --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0. Every private helper this task introduces is exercised by its own tests — no dead-code waivers (`#[allow]`) permitted.

- [x] 2a.2

### Task 2a.3: the collector scaffold and the route-level walk

**Files:**
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified — `pub(crate) extension_requirements: HostRequirements` field, default Unknown, accessor `fn extension_requirements(&self)`, `pub(crate) fn with_extension_requirements` setter — widened to `pub` in 3b.3)
- `crates/camel-core/src/host_profile.rs` (modified)

**Steps:**
1. Add `Need { location: String, kind: NeedKind, needed_for: &'static str }` with `pub enum NeedKind { Capability(HostCapability), Component(String), Consumer(String), Unclassified(String), Named { kind: ExtensionKind, name: String, source: Option<String> } }` (`source` is `Some` for named languages — the expression text, so engine rules can see the actual date function, not a substring). `Need` and `NeedKind` are `pub` — they are the public collector's return type, so no dead-code arises before 2a.5.
2. `struct Collect { needs: Vec<Need> }` with helpers `cap`, `unclassified`, `named`, `declared`, `uri` (producer), `consumer`, `expression`, `value`, `error_handler`, `steps` (spike route_capability.rs:352-486).
3. `pub fn collect_route(route: &RouteDefinition) -> Vec<Need>` (public from this task on — needs collection is the honest public surface and keeps the lib build warning-free before the checker lands): consumer need from `route.from_uri()`; unit-of-work `on_complete`/`on_failure` URIs as producer needs; steps from the pub `steps` field with location `steps[i]...` (delegating each step to the table ported in 2a.4); error-handler walk (dlc URI producer, retry → AsyncSleep, `handled_by` URI producer); circuit breaker → MonotonicClock + InstanceLocalState and the breaker FALLBACK SIDECAR (`circuit_breaker_fallback`, route_definition.rs:795 — a `Vec<BuilderStep>`) walked step by step at location `circuit_breaker.fallback[i]`; `CircuitBreakerConfig::fallback` itself is an OPAQUE `BoxProcessor`, not steps — it contributes `has_extension_points = true` (consulting `extension_requirements`), never a step walk; if the route has error-handler policies, `on_steps`, a fallback (either carrier), or security policy/authenticator → `declared(...)` reading `route.extension_requirements()` (spike route_capability.rs:1033-1082). The `with_extension_requirements` setter stays `#[cfg(test)]`-gated here (production authors call it from 3b.3/3b.4).
4. Language `expression()` helper: emit `NeedKind::Named { kind: Language, name, source: Some(text) }` for every language name — built-in or not (resolution happens in the checker, not the collector).

**Tests:** (host_profile.rs `mod tests`, route-level)
- `from_uri_is_a_consumer_need`, `unit_of_work_hooks_are_producer_needs`: exact NeedKind per route field. Expected: pass.
- `error_handler_walks_dlc_retry_and_handled_by`: route error handler with dlc URI, retry policy, handled_by URI → needs contain the producer URIs and AsyncSleep for retry at `error_handler.policies[0]` locations. Expected: pass.
- `circuit_breaker_needs_clock_state_and_walks_fallback`: breaker route → MonotonicClock + InstanceLocalState at `circuit_breaker...` + fallback steps walked. Interim note: until 2a.4 lands the step table, `step()` is a temporary stub emitting `Unclassified` per step (recursing declarative nested steps via `steps()`) so this task compiles and tests green; 2a.4 replaces the stub with the normative table and this assertion then exercises the real port. Expected: pass.
- `extension_declaration_consulted_when_present`: route with `with_extension_requirements(unknown())` + error-handler policies → unclassified need emitted for the extension declaration. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core --lib` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 2a.3

### Task 2a.4: the exhaustive step table port

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified)

**Steps:**
1. Port the `step()` match EXHAUSTIVELY over every `BuilderStep` variant (56 today; no `_` arm — adding a variant must fail compilation here), following the normative table in SPEC R3 row by row, with these exact deviations from the spike: (a) `Enrich` emits producer URI + the strategy rules but NO AsyncSleep (main discards `timeout_ms`); (b) `PollEnrich` emits its resource URI as a CONSUMER need and AsyncSleep for the configured-or-effective-default timeout; (c) named strategies are NOT emitted — `Enrich`/`PollEnrich` strategies need nothing (fixed built-in set); (d) `Named` for languages carries `source: Some(expression_text)`; (e) programmatic `Split` emits `Unclassified("split expression closure")` in this phase — 3a.6 switches the arm to the `SplitterConfig` bound claim; (f) `RecipientList`/`DeclarativeRecipientList` emit BOTH DynamicDispatch and, for the programmatic form, `Unclassified("target closure")` — independent needs.
2. Declarative value-carrying steps (log/throw/set_header/set_body/set_property) route through `value()`; predicate-carrying declarative steps (filter/choice/loop/do_try/script/validate/sort) route through `expression()`; programmatic closure forms emit `Unclassified`.

**Tests:** (host_profile.rs `mod tests`, step-level)
- `nested_locations_are_path_shaped`: route `split(steps: [delay])` collected → a Need with location containing `split.steps[0].delay`. Expected: pass.
- `unclassified_processor_yields_unknown`: route with one `BuilderStep::Processor(opaque)` → one Need `Unclassified`. Expected: pass.
- `classified_step_carries_its_declaration`: `BuilderStep::Classified(ClassifiedProcessor::new(box, of([AsyncSleep])))` → Need `Capability(AsyncSleep)`, no Unknown. Expected: pass (SPEC R3 s1).
- `enrich_producer_poll_enrich_consumer`: enrich route → producer URI need, NO AsyncSleep; poll_enrich route → Consumer need for its resource + AsyncSleep (default). Expected: pass.
- `recipient_list_closure_unknown_despite_dynamic_dispatch`: programmatic RecipientList → needs contain BOTH `Capability(DynamicDispatch)` AND `Unclassified`. Expected: pass.
- `wire_tap_needs_detached_tasks`, `throttle_needs_clock_and_instance_state`, `aggregate_needs_shared_state_background_and_clock`, `cache_needs_shared_and_wall_clock`, `transacted_needs_transactions`, `sampling_needs_instance_state`, `declarative_function_needs_out_of_process`, `layer_and_layered_to_are_unclassified`: one test each asserting the exact needs from the SPEC table rows. Expected: pass.
- `simple_date_expression_carries_source`: collector emits `Named { Language, "simple", source }` with the expression text (checker interpretation tested in 2a.5). Expected: pass.

**Acceptance:**
- Walker exhaustiveness evidence is COMPILER-proven by an ACTUAL MUTATION, recorded in the task report: (1) temporarily add a dummy `BuilderStep` variant and run `cargo check -p camel-core` → the compiler MUST emit E0004 (non-exhaustive patterns) pointing AT the `step()` match in host_profile.rs (capture the diagnostic text); (2) revert the dummy variant and re-run `cargo check -p camel-core` → clean. A green build or the `_ =>` grep alone proves nothing (an `other =>` arm would also compile green) — the E0004-at-the-walker record is the evidence. `cargo test -p camel-core --lib` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 2a.4

### Task 2a.5: the checker and the public validate functions

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified)

**Steps:**
1. `struct CheckError`-free design: `fn check(route_id: &str, needs: &[Need], profile: &HostProfile, ext: &dyn NamedExtensions) -> Result<(), HostCapabilityError>` — pushes EVERY violation (never stops at the first): capability needs via `profile.availability`; Component/Consumer needs rejected when the respective scheme list is `Some` and lacks the scheme (`Unavailability::NotConfigured`, reason names the configured list; None = unrestricted); `Unclassified` needs rejected unless `profile.accepts_unclassified()`; `Named` needs resolved via `ext.resolve(kind, name)`: `Registered(reqs)` → Declared needs checked against availability (Unknown → unclassified rejection), `Unresolved` → unclassified rejection, `EngineBuiltIn(lang)` → engine rules applied to the carried source: Simple → date-slot semantics FOLLOWING THE EXISTING `camel-language-simple` parser (reuse its date-function detection or mirror its grammar — do NOT invent independent comma/whole-body heuristics); a helper `fn simple_source_uses_date_function(source: &str) -> bool` recognises `date:` only where the simple grammar treats it as a function, so a literal message containing the text `date:` mid-sentence does NOT trigger WallClock; JsonPath/XPath (nothing), Rhai/JavaScript/MiniJinja → BlockingExecution.
2. `pub fn validate_route_capabilities(route: &RouteDefinition, profile: &HostProfile, ext: &dyn NamedExtensions) -> Result<(), HostCapabilityError>` = collect_route + check; `pub fn validate_error_handler_capabilities(route_id: &str, handler: &ErrorHandlerConfig, declared: &HostRequirements, profile: &HostProfile, ext: &dyn NamedExtensions) -> Result<(), HostCapabilityError>` (walks the handler config, unions `declared`, checks; the helper takes the admitted route's `route_id` and emits its violations with the `global_error_handler...` location prefix directly, so inherited violations keep the route id — for the global-handler carrier in 3b.5).
3. Violations carry route_id, location, requirement, kind, reason, needed_for — the reason strings for unclassified/scheme rejections mirror the spike ("restricted profiles reject extension points nobody classified", "scheme not among the configured components/consumers").

**Tests:**
- `violations_are_located_and_typed`: throttle route on a bare restricted profile → Err with violation { route_id, location contains "throttle", HostRequirement::Capability(InstanceLocalState), needed_for "token bucket" }; error Display names the profile. Command: `cargo test -p camel-core --lib violations_are_located_and_typed`. Expected: pass.
- `one_rejection_reports_nested_and_language_violations` (SPEC R3 s4 shape): route whose declarative split contains a delay step and whose log message is an expression in a custom language, on a restricted profile providing neither need → ONE Err with both violations: the nested delay location and the log's language-derived unclassified violation. Command: `cargo test -p camel-core --lib one_rejection_reports_nested_and_language_violations`. Expected: pass.
- `engine_builtin_classification_applies_to_the_entry_not_the_name`: with a stub lookup where "jsonpath" resolves `Registered(Declared(empty))` (a custom entry) and "simple" resolves `EngineBuiltIn(Simple)`: a `${jsonpath(...),language='jsonpath'}` expression yields NO violation (custom declared-empty), an engine `simple` date expression yields WallClock, an engine `simple` plain expression yields nothing, and a `simple` message whose LITERAL text contains `date:` mid-sentence (e.g. `the date: column`) yields nothing — the detector matches the function position, not the substring. Expected: pass.
- `unregistered_language_is_unknown`: stub lookup Unresolved → unclassified violation. Expected: pass.
- `scheme_needs_use_the_mapped_component_requirement`: route with `to("http://x")` on a restricted profile with empty producer list → violation `HostRequirement::Component("http")` at the to-step location, kind NotConfigured. Expected: pass.
- `native_profile_produces_no_host_capability_error`: throttle+closure+bean route on native with `NoExtensions` → Ok(()). Expected: pass (SPEC R4 scenario 1, CB scenario 3 at unit level).

**Acceptance:**
- `cargo test -p camel-core --lib` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 2a.5

### Task 2a.6: ported route-level validation tests

**Files:**
- `crates/camel-core/tests/host_profile_validation_test.rs` (new)

**Steps:**
1. Port the spike's route-level validation tests (spike crates/camel-core/tests/route_capability.rs — read with git show) that match the blessed spec, adapted: `restricted_rejects_unprovided_capability_and_unclassified`, `native_accepts_everything`, `state_capabilities_are_distinct` (instance-local profile admits sampling; shared/durable rejected), `enrich_needs_producer_scheme_poll_enrich_consumer_scheme`, `accepting_unclassified_waives_only_unknown`, `language_table_pinned` (engine simple date→WallClock, rhai→BlockingExecution), `registry_declared_bean_checked_against_availability` (stub lookup Registered(Declared([AsyncSleep])) on a profile without AsyncSleep → violation), `error_handler_retry_dead_letter_and_breaker_are_walked` (route with an error handler carrying dlc URI + retry and a circuit breaker with fallback → violations/needs for the producer URIs, retry AsyncSleep, breaker clock+state, and the walked fallback — the route-level walk test).
2. Each test builds a RouteDefinition directly (the DSL is not classified yet — use `BuilderStep::Processor`/`Classified` and declarative steps).

**Tests:** the eight named above ARE the test list; commands `cargo test -p camel-core --test host_profile_validation_test`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core` exit 0 (full crate lane); `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo test -p camel-cli --no-default-features --features flavor-regular,exec` exit 0 (phase lane per design).

- [x] 2a.6

## Phase 2b: admission wiring (first adapter)

### Task 2b.1: typed carrying through the domain and registration port

**Files:**
- `crates/camel-core/src/lifecycle/domain/error.rs` (modified)
- `crates/camel-core/src/lifecycle/application/commands.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/runtime_execution.rs` (modified — mandatory)
- `crates/camel-core/src/lifecycle/application/runtime_bus.rs` (modified — the `RouteRegistrationPort` impl where errors are stringified today)

**Steps:**
1. Add `DomainError::HostCapability(HostCapabilityError)` (Clone, PartialEq, Eq — HostCapabilityError derives all three in 1.1) with a Display arm `route rejected by host profile '…'`.
2. Fix EVERY stringify point on the registration crossing — mandatory, not "if needed": `runtime_execution.rs:21-31` (`to_domain` currently flattens everything to `DomainError::InvalidState(e.to_string())` — the typed variant must cross typed); `lifecycle/application/runtime_bus.rs:355-368` (the `RouteRegistrationPort` impl); `commands.rs:310-313` (the outbound DomainError→CamelError map — add `DomainError::HostCapability(e) => CamelError::HostCapability(e)`).
3. Keep every other error's existing conversion untouched.

**Tests:**
- `domain_error_round_trips_host_capability`: `DomainError::HostCapability(err)` → outbound map → `CamelError::HostCapability` with identical violations (profile name, location, kind, reason — assert every field). Command: `cargo test -p camel-core --lib domain_error_round_trips_host_capability`. Expected: pass; and MUTATION-CHECKED: the reviewer verifies the test fails when the outbound `HostCapability` arm is deleted (then the error becomes `RouteError(text)` and the typed match no longer holds).
- `runtime_execution_keeps_the_variant_typed`: `to_domain(CamelError::HostCapability(err))` yields `DomainError::HostCapability` (not `InvalidState(String)`). Expected: pass; mutation-checked by removing the conversion arm.

**Acceptance:**
- `cargo test -p camel-core --lib` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 2b.1

### Task 2b.2: context builder installs the profile; live registries gain provenance and the lookup

**Files:**
- `crates/camel-core/src/context_builder.rs` (modified)
- `crates/camel-core/src/context.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified)
- `crates/camel-core/src/language_registry.rs` (modified — engine installs record origin)
- `crates/camel-processor/src/aggregator.rs` (modified — reshape `SharedLanguageRegistry` to store `LanguageEntry` records; NO side registry, no parallel metadata map)
- `crates/camel-core/src/host_profile.rs` (modified — the registry-backed lookup)
- `crates/camel-core/tests/runtime_commands_test.rs` (modified — constructs the old map type at :73-81; migration site)
- `crates/camel-bench/benches/aggregate_expr.rs` (modified — constructs the old map type at :36-40; migration site)

**Steps:**
1. `CamelContextBuilder` gains `host_profile: HostProfile` (default `HostProfile::default()` = native) with `pub fn host_profile(mut self, profile: HostProfile) -> Self`; `build()` flows it into `CamelContext` (new field) and from there into `RouteController` config and the compiler (mirror how `supervision_config`/`intercept_rules` flow; route_controller.rs:75 shows the global-error-handler config precedent).
2. Language provenance — ONE registry entry record, no parallel metadata map: reshape `SharedLanguageRegistry`'s storage (camel-processor/src/aggregator.rs:27) from `HashMap<String, Arc<dyn Language>>` to `HashMap<String, LanguageEntry>` where `LanguageEntry { language: Arc<dyn Language>, origin: LanguageOrigin, declaration: HostRequirements }`; migrate EVERY direct map-operation caller IN THE SAME TASK — grep `SharedLanguageRegistry` across `crates/camel-processor/src` and `crates/camel-core/src`, **and also `crates/camel-core/tests/runtime_commands_test.rs:73-81` and `crates/camel-bench/benches/aggregate_expr.rs:36-40` (they construct the old map type)**, replace raw `map.get/insert/iter` accesses and old-map constructions with entry accessors (`.language()`, `.origin()`, `.declaration()`), and list every migrated file in the commit body. REGISTRY OWNERSHIP (binding): classified language **registration** lives in `camel-core`; the entry + origin identity **storage** lives in `camel-processor` (`SharedLanguageRegistry`); **no processor-to-core dependency** may be introduced (camel-processor may name `camel_api::HostRequirements` only). The processor-owned identity types are DEFINED in `camel-processor` beside the record: `pub enum LanguageOrigin { Engine(EngineLanguageKind), Registered }` and `#[non_exhaustive] pub enum EngineLanguageKind { Simple, JsonPath, XPath, Rhai, JavaScript, MiniJinja }` — they name no camel-core type; camel-core's `NamedExtensions` impl maps `EngineLanguageKind` → `EngineLanguage` (2a.1) when resolving `EngineBuiltIn`. If any `pub` field or method exposes the raw map type, the change is source-breaking: mark the commit `!:` with a migration note; if accessors already mediate, it is additive. The key-consistency hazard this closes: an existing caller replacing `simple` through direct map access must not inherit the engine claim — with one record, replacing the entry replaces origin+declaration with it. `language_registry.rs:40-85` installs built-ins as `LanguageEntry { origin: LanguageOrigin::Engine(EngineLanguageKind::…), .. }` (camel-core constructs the processor-owned kind); custom handles entering via `context_builder.rs:107` default `LanguageOrigin::Registered` / Unknown.
3. Implement `NamedExtensions` for the context over the LIVE handles (one record per name — implementation, origin and declaration travel together, never a snapshot): engine-origin entry → resolve the `EngineLanguage` identity; `Registered` → `Registered(declaration)` (Unknown until 3b.2); absent → `Unresolved`. Bean names → `Unresolved` until 3b.1.
4. The controller and compiler receive the lookup resolved at admission time — a hot-reload prepare must read the LIVE registries (the lookup closes over the registry handles, not a copy of their contents).

**Tests:**
- `builder_defaults_to_native`: `CamelContextBuilder::new()...build()` → context profile is native (accessor or observable: any route admitted). Command: `cargo test -p camel-core --lib builder_defaults_to_native`. Expected: pass.
- `restricted_profile_flows_to_controller_and_compiler`: builder with `restricted("t").into()` → controller-held profile name is "t". Expected: pass.
- `lookup_resolves_engine_builtin_language`: context with the rhai language feature (workspace feature `lang-rhai` may be needed — use `simple`, always present) → `ext.resolve(Language, "simple")` is `EngineBuiltIn(Simple)`; `resolve(Language, "no-such-lang")` is `Unresolved`; a user-registered custom language resolves `Registered(Unknown)` — engine origin is recorded at installation, not inferred from the name. Expected: pass.
- `side_map_consistent_with_main_map`: replaced by `entry_record_replaces_origin_with_the_object`: replacing the entry under an existing key (the direct-map hazard) also replaces origin and declaration — a re-registered `simple` is no longer `Engine`-origin. Expected: pass.
- `lookup_reads_the_live_registry`: register a custom language AFTER `context.build()` but before admission → the lookup sees it (kills snapshot implementations). Expected: pass.
- `engine_builtin_rhai_yields_blocking_execution_need` (`#[cfg(feature = "lang-rhai")]` — the design-named test, owned here because the lookup lands in this task): a route expression in engine-provided `rhai` yields the `BlockingExecution` need through the wired lookup. Run under `cargo test -p camel-core --features lang-rhai --lib`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core --lib` exit 0; `cargo test -p camel-core --features lang-rhai --lib engine_builtin_rhai` exit 0 (the gated test actually builds and runs in its lane); `cargo test -p camel-processor` exit 0 (SharedLanguageRegistry change); **the migration-scope targets compile: `cargo test -p camel-core --test runtime_commands_test` exit 0 and `cargo check -p camel-bench --benches` exit 0**; `cargo clippy -p camel-core -p camel-processor --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 2b.2

### Task 2b.3: admission checks at registration and compilation

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified — the managed-build hook)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified — the compile-only hook)
- `crates/camel-core/tests/admission_paths_test.rs` (new — public seams only: registration, direct compilation, and the public `execute_reload_actions` paths for prepare/dry-run)

**Steps:**
1. ONE managed-build hook: inside `RouteController::build_managed_route` (~608, after the duplicate check, before the security-plan compile ~629) run `validate_route_capabilities(definition, profile, lookup)`; on Err return `CamelError::HostCapability(e)` typed. `add_route` (~556) routes through the same managed build — do NOT add a second hook there (its independent mutation test cannot work while the managed-build check exists).
2. ONE compile-only hook: at the top of `compile_route_impl` (~717, before `build_producer_context` ~730) run the same validation — this serves direct compilation and dry-run; hot-reload prepare arrives through `build_managed_route` (route_staging.rs:72).
3. Test seams: ALL tests run through PUBLIC surfaces — `add_route_definition`, the direct-compilation seam below, and `execute_reload_actions` (an `Add` action with a stub `FunctionReloadContext` exercises prepare; a `Swap` action without a function context exercises dry compilation). DIRECT-COMPILATION SEAM (binding, used verbatim by 3a.5 and 3b.5): capture the `RouteControllerHandle` through `CamelContextBuilder::with_execution_factory` returning the normal `RuntimeExecutionAdapter` (the factory receives the handle; build the adapter around it exactly as the default path does), and call the handle's public compile method (`RouteControllerHandle::compile_route_definition`, controller_actor_commands.rs:378) on the profiled context — **no new API**. Do NOT add public route-compilation APIs merely for tests and do NOT rely on `pub(crate)` facades.
4. Interim posture per design: extension points whose carrier does not exist resolve Unknown and reject on restricted profiles; `ClassifiedProcessor` requirements are honored; programmatic split expressions stay Unknown (3a adds the claim).

**Tests:** (every test asserts exact typed violation fields: requirement, kind, reason, location, route_id; every check-mutation listed must make the named test fail. In-crate/integration tests build `RouteDefinition`s DIRECTLY — camel-core cannot construct the YAML/JSON/canonical authoring forms; downstream authoring parity lives in 3a.5)
- `registration_rejects_with_the_typed_error` (SPEC CB s1, integration): context with `restricted("t")` (consumer schemes `["direct"]`); `add_route_definition` of a throttle route (from `direct://in`) → Err `CamelError::HostCapability` with violation `Capability(InstanceLocalState)`, kind `NotConfigured`, location containing "throttle". Command: `cargo test -p camel-core --test admission_paths_test`. Expected: pass; MUTATION: deleting the managed-build check makes this and the next test fail.
- `hot_reload_prepare_rejects` (integration, PUBLIC reload path): `execute_reload_actions` (reload_actions.rs:98) with an `Add` action and a stub `FunctionReloadContext` exercises the prepare seam → assert the typed `ReloadError.error` is `CamelError::HostCapability`. Expected: pass; same mutation sensitivity as registration.
- `compilation_rejects_the_same_route` (SPEC CB s2, integration): direct compilation through the DIRECT-COMPILATION SEAM (capture the `RouteControllerHandle` via `with_execution_factory` returning the normal `RuntimeExecutionAdapter`; call the handle's public `compile_route_definition` on the profiled context — no new API; setup names the restricted builder `restricted("t")`) → same typed error, same capability. Expected: pass; MUTATION: deleting the compile-only hook makes this and the next test fail.
- `dry_run_rejects` (integration, PUBLIC reload path): `execute_reload_actions` `Swap` action WITHOUT a function context exercises dry compilation → typed `ReloadError.error`. Expected: pass; same compile-hook mutation sensitivity.
- `native_admits_every_route_and_adds_no_error` (CB s3, integration): default context; throttle+closure+bean route registers and compiles; no HostCapabilityError anywhere. Expected: pass.
- `error_stays_typed_across_the_registration_port` (SPEC R5 s2, integration): the rejection surfaces to the `CamelContext::add_route_definition` caller as the typed variant with violations intact (no text flattening anywhere in the chain). Expected: pass.

**Acceptance:**
- `cargo test -p camel-core` exit 0; `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 2b.3

## Phase 3a: built-in classification

### Task 3a.1: SplitterConfig bound claims

**Files:**
- `crates/camel-api/src/splitter.rs` (modified)
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified — the Split Debug snapshot at :1636 if the updated manual `Debug` moved it)

**Steps:**
1. Add private fields `expression_requirements: HostRequirements` (default Unknown) and `vouched_expression: Option<SplitSource>` to `SplitterConfig` (spike splitter.rs:340-470 is the source). `expression` is a PUBLIC field with NO setter — replacement happens by direct assignment, so the claim binding is evaluated AT ACCESSOR TIME: `expression_requirements()` returns Unknown unless `vouched_expression` is `Some(v)` and `expression.is_same_expression(&v)` (the existing pointer-identity check at splitter.rs:29-49) — port that helper if missing. Update the manual `Debug` and its snapshot assertion (route_definition.rs:1636) IN THIS TASK so the camel-api and camel-core lanes stay green.
2. `with_expression_requirements(HostRequirements)` records the claim AND `vouched_expression = Some(current expression)`; `expression_requirements()` applies the identity check (stale claim reads Unknown).
3. Classified constructors `body_lines()` and `body_json_array()` (`new(built-in source).with_expression_requirements(none())`); update the manual `Debug` to print the effective claim.
4. Struct-literal compatibility: adding private fields breaks the in-tree struct literals (2 sites in splitter.rs, 1 in camel-core route_definition.rs) — convert them to `SplitterConfig::new(...)` + fluent setters in this task. Commit convention (ADR-0090): the struct-literal break is source-breaking for external literals — use the `!:` marker and a migration note (use `new()` + setters).

**Tests:** (splitter.rs tests)
- `splitter_claim_lapses_on_expression_replacement` (SPEC R2 s3): `SplitterConfig::new("a").with_expression_requirements(none())`, then DIRECT assignment `config.expression = different_source;` → `expression_requirements().is_unknown()`; reassigning the vouched expression keeps the claim. Command: `cargo test -p camel-api splitter_claim_lapses`. Expected: pass.
- `body_lines_declares_nothing`: `SplitterConfig::body_lines().expression_requirements() == none()`; same for `body_json_array()`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-api` exit 0; `cargo clippy -p camel-api --all-targets -- -D warnings` exit 0; `cargo xtask lint-non-exhaustive` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3a.1

### Task 3a.2: DSL lowerings classify at construction

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/tests/common/mod.rs` (modified — assertions for lowerings exercised through the shared drivers)
- `crates/camel-dsl/tests/stream_cache_integration.rs` (modified — its step-type assertion)
- `crates/camel-dsl/tests/convert_body_integration.rs` (modified — the convert_body_to step-type assertion invalidated by this task's lowering)
- `crates/camel-dsl/tests/rest_raw_e2e.rs` (modified — negotiation-gate skip predicate)
- `crates/camel-dsl/tests/rest_stream_contract_e2e.rs` (modified — negotiation-gate skip predicate)
- `crates/camel-dsl/tests/rest_negotiation_e2e.rs` (modified — compiled_gate extractor)
- `crates/camel-dsl/tests/rest_xml_e2e.rs` (modified — step-0 negotiation-gate assertion)

**Steps:**
1. Port the spike's lowering classification (spike compile.rs — commits equivalent to `feat(dsl,builder): classify built-in lowerings`) INTO THIS TASK together with every assertion those lowerings invalidate — the full DSL lane must be green at task end: lowerings that build processors from LITERAL inputs emit `BuilderStep::Classified(ClassifiedProcessor::pure(...))`: set_body literal value, set_header literal value, log with literal message, convert_body_to, stream_cache, content negotiation, throw with literal message/data. Update the affected assertions in the same task (e.g. `crates/camel-dsl/tests/stream_cache_integration.rs:101` and the lowerer tests). In `crates/camel-dsl/tests/rest_raw_e2e.rs:196` and `crates/camel-dsl/tests/rest_stream_contract_e2e.rs:94` widen the gate-skip predicate to `matches!(step, BuilderStep::Processor(_) | BuilderStep::Classified(_))` (the content-negotiation gate is now Classified; header steps stay declarative and `common::compile_header_step` must not receive the gate step). In `crates/camel-dsl/tests/rest_negotiation_e2e.rs:129` (`compiled_gate`) change the arm to `Some(BuilderStep::Classified(cp)) => cp.processor().clone()` and update its doc comment (line 119) to say `BuilderStep::Classified`. In `crates/camel-dsl/tests/rest_xml_e2e.rs:152` change the step-0 assertion to `matches!(&steps[0], BuilderStep::Classified(_))`. Steps 1 and 3 (unmarshal/marshal) stay `Processor`.
2. Inline-handler composition (`compile.rs:1030-1061`) currently filters for `BuilderStep::Processor` only — keep BOTH classified and unclassified processors when composing inline handler pipelines, and pin that an inline `handled: true` literal step still RUNS (a behaviour test, not just a type assert).
3. `marshal`/`unmarshal` lowerings stay UNCHANGED (`BuilderStep::Processor(OpaqueProcessor)`) — data formats load descriptors through unclassified code and are Unknown per SPEC R3/R6 (the spike's classified-with-Unknown form is NOT ported; OpaqueProcessor already means Unknown). Opaque, never silently vouched pure.
4. Expression-valued forms (set_body from expression, log from expression, script, declarative splits) stay declarative — classified by the walk.
5. Built-in split expressions in the DSL: follow the language-resolution rule (they are language expressions; the walker resolves them). `DeclarativeSplit` needs no new lowering.

**Tests:**
- `dsl_literal_lowerings_are_classified`: set_body literal, set_header literal, log literal, convert_body_to, stream_cache, content-negotiation, throw literal each lower to `BuilderStep::Classified(cp)` with `cp.requirements() == none()`. Command: `cargo test -p camel-dsl dsl_literal_lowerings_are_classified`. Expected: pass.
- `dsl_marshal_stays_unclassified`: marshal/unmarshal lower to `BuilderStep::Processor(_)`. Expected: pass.
- `inline_handler_runs_the_literal_step`: an inline handler containing a `handled: true` literal step (now Classified) still executes. Command: `cargo test -p camel-dsl inline_handler_runs_the_literal_step`. Expected: pass.
- Full DSL lane green WITH the updated assertions: `cargo test -p camel-dsl`. Expected: 0 failures.

**Acceptance:**
- `cargo test -p camel-dsl` exit 0 (full lane, assertions co-landed); `cargo clippy -p camel-dsl --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3a.2

### Task 3a.3: remaining DSL assertion sweep

**Files:**
- `crates/camel-dsl/tests/common/mod.rs` (modified — if any driver-side assertion remains)
- `crates/camel-dsl/tests/rest_form_e2e.rs` (modified — if it asserts now-Classified lowerings)
- `crates/camel-dsl/tests/rest_negotiation_e2e.rs` (modified — same)
- `crates/camel-dsl/tests/rest_xml_e2e.rs` (modified — same)

**Steps:**
1. `grep -rn "BuilderStep::Processor" crates/camel-dsl/tests/` and update every REMAINING assertion whose lowering is now Classified (the spike counted ~25 in total; 3a.2 landed its own) in exactly the files listed above. The 2a.2 driver arms already drive Classified processors.
2. Do not weaken assertions: replace `matches!(step, BuilderStep::Processor(_))` with `matches!(step, BuilderStep::Classified(_))` (or the `cp.processor()` equivalent) — never add a catch-all.
3. Keep tests asserting Processor for lowerings that REMAIN Processor (marshal/unmarshal, closures) untouched.

**Tests:**
- `rest_e2e_lowering_assertions_hold` (camel-dsl, in `crates/camel-dsl/tests/rest_negotiation_e2e.rs`, using that file's driver and `tests/common/mod.rs`): Arrange: author one route per touched lowering across the swept drivers (the `rest_form_e2e`/`rest_negotiation_e2e`/`rest_xml_e2e` fixtures and the shared `tests/common/mod.rs` drivers), including both a now-Classified literal lowering and a Processor-staying form (marshal or closure); Act: lower every route through the DSL; Assert: each assertion edited in this sweep matches the actual lowered step (`matches!(step, BuilderStep::Classified(_))` for literal lowerings, `matches!(step, BuilderStep::Processor(_))` for marshal/closures), with no catch-all arm added anywhere. Command: `cargo test -p camel-dsl rest_e2e_lowering_assertions_hold`. Expected: pass.
- Full DSL suite: `cargo test -p camel-dsl`. Expected: 0 failures; no assertion silently loosened (reviewer diffs assertion lines).

**Acceptance:**
- `cargo test -p camel-dsl` exit 0; `cargo fmt --check --all` exit 0; `cargo clippy -p camel-dsl --all-targets -- -D warnings` exit 0.

- [x] 3a.3

### Task 3a.4: builder lowerings classify; process_classified escape hatch

**Files:**
- `crates/camel-builder/src/lib.rs` (modified)

**Steps:**
1. Builder methods building processors from literals emit `BuilderStep::Classified(ClassifiedProcessor::pure(..))`: `set_header`, literal `set_body`, `convert_body_to`, `stream_cache` (spike builder lib.rs:88-260 is the source; `transform` alias inherits set_body).
2. Closure-taking methods (`process`, `process_fn`, `map_body`, `set_body_fn`, `set_header_fn`) stay `BuilderStep::Processor(OpaqueProcessor)` (Unknown).
3. Builder `marshal`/`unmarshal` stay Unknown (unchanged lowering, same rule as the DSL).
4. Add `pub fn process_classified(mut self, processor: BoxProcessor, requirements: HostRequirements) -> Self` (PUBLIC — the author's vouching escape hatch, SPEC R6 s1: external route authors call it) pushing `BuilderStep::Classified(ClassifiedProcessor::new(...))` (spike lib.rs:88-95).

**Tests:**
- `builder_literal_lowerings_are_classified`: set_header, literal set_body, convert_body_to, stream_cache produce `Classified` with empty requirements. Command: `cargo test -p camel-builder builder_literal_lowerings_are_classified`. Expected: pass.
- `builder_closures_stay_unknown`: process/map_body produce `Processor(_)`. Expected: pass.
- `process_classified_vouches` (SPEC R6 s1): a route step built via `process_classified(box, none())` passes the 2a.5 checker on a restricted profile that **allows the fixture's from-scheme** (e.g. `restricted("t")` with consumer schemes `["direct"]` for a `from direct://in` fixture — a bare restricted profile rejects every consumer scheme and would fail this fixture for the wrong reason); the same processor via `process(...)` is rejected as unclassified. Expected: pass.

**Acceptance:**
- `cargo test -p camel-builder` exit 0; `cargo clippy -p camel-builder --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3a.4

### Task 3a.5: four-surface parity fixtures

**Files:**
- `crates/camel-dsl/tests/host_capability_parity_test.rs` (new — YAML/JSON/canonical/builder forms through PUBLIC seams: `add_route_definition`, direct compilation, and `execute_reload_actions` (Add+stub FunctionReloadContext = prepare; Swap without function context = dry compile), asserting typed `ReloadError.error` on the reload paths)

**Steps:**
1. Fixture `aggregate_shared_state`: one route needing SharedState authored four ways — YAML, JSON, canonical v2 document, Rust builder — each admitted through the public entry points: `add_route_definition` (registration), direct compilation **through the 2b.3 DIRECT-COMPILATION SEAM (capture the `RouteControllerHandle` via `CamelContextBuilder::with_execution_factory` returning the normal `RuntimeExecutionAdapter`; call the handle's public `compile_route_definition` on the profiled context — no new API)**, and the reload paths (`execute_reload_actions` Add = prepare, Swap = dry compile), asserting typed `ReloadError.error` where a reload action is exercised. Profile: `restricted("t")` with consumer schemes `["direct"]` (routes use `from direct://in`) and no capabilities. Use an aggregate configuration representable through all four real paths that does NOT trigger a lifecycle-split compile error; if no such aggregate exists, split the assertion: host admission passes the validate stage while the route separately fails with the EXISTING compile-only `RouteError` (route_compiler_ext.rs:744-752) on native — assert both facts explicitly, never a bare compile error counted as a host verdict. Assert: on the restricted profile all four surfaces produce `CamelError::HostCapability` naming the same route id and `SharedState`; on native all four produce no host-capability error.
2. Fixture `scheme_separation`: `from http://in` + `to http://out` on a restricted profile with consumer schemes `["http"]`, producer list empty → exactly ONE violation, `HostRequirement::Component("http")` at the to-step location, kind `NotConfigured`, zero capability violations.
3. Fixture `literal_lowering_accepted`: set_body-literal route (YAML + Rust builder) on a restricted profile providing no capabilities but consumer schemes `["direct"]` (route uses `from direct://in`) → passes host admission AND the lowered step is `BuilderStep::Classified`.
4. Unchanged-behaviour asserts: canonical v2 still rejects a route-local error handler with its EXISTING error (not a host-capability error); canonical v2 still rejects a Classified step with the canonical rejection (from 2a.2).

**Tests:** the four fixtures above ARE the test list; command `cargo test -p camel-dsl --test host_capability_parity_test`. Expected: pass. (SPEC CB s4; design 3a fixtures.)

**Acceptance:**
- `cargo test -p camel-dsl` exit 0; `cargo test -p camel-core` exit 0; `cargo clippy -p camel-dsl -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3a.5

### Task 3a.6: splitter claim wired into the walk; enrichment fixtures

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified — the `Split` arm reads the bound claim)
- `crates/camel-dsl/tests/host_capability_parity_test.rs` (modified)

**Steps:**
1. Switch the programmatic `Split` walker arm from `Unclassified("split expression closure")` to `declared(config.expression_requirements())` (the field exists since 3a.1); declarative splits keep walking their expression. Also move the Splitter `Debug`-snapshot assertion (route_definition.rs:1636 asserts Split's Debug, which embeds SplitterConfig's manual Debug — updated by 3a.1's new claim fields) into this task's green set if 3a.1 left it failing.
2. Fixture `splitter_claim_admitted`: builder route with `SplitterConfig::body_lines()` (claim none), `from direct://in`, on a restricted profile with consumer schemes `["direct"]` and no capabilities → passes host admission; the same route with a closure-expression split → rejected as unclassified.
3. Fixture `enrichment_scheme_roles`: enrich resource at `http://...` on a restricted profile with producer schemes `[]` → producer-scheme violation; poll_enrich resource at `http://...` with consumer schemes `["http"]` → admitted on the scheme axis; PRODUCER-ONLY direction: poll_enrich resource on a profile with ONLY producer schemes `["http"]` (consumer list empty) → rejected at the poll resource (consumer axis); plain Enrich SUCCESS: enrich resource at `http://...` with producer schemes `["http"]` and NO AsyncSleep provided → passes host admission (no timer need); with `AsyncSleep` unprovided, omitted-timeout poll_enrich adds an AsyncSleep violation at the poll step while plain enrich adds none; and a route whose enrich step names a typo'd strategy keeps the existing lowering `ProcessorError` (configuration error), producing no host-capability violation — `unknown_enrich_strategy_is_a_configuration_error_not_host_capability` exercises this clause.

**Tests:**
- `splitter_bound_claim_reaches_the_checker`, `enrich_producer_list_poll_enrich_consumer_list`, `poll_enrich_rejected_on_producer_only_profile`, `enrich_with_producer_scheme_passes_without_timer_permission`, `poll_enrich_default_timeout_needs_async_sleep_enrich_does_not`, `unknown_enrich_strategy_is_a_configuration_error_not_host_capability`: the six fixtures above; command `cargo test -p camel-dsl --test host_capability_parity_test` and `cargo test -p camel-core --lib`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core -p camel-dsl` exit 0; `cargo clippy -p camel-core -p camel-dsl --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3a.6

## Phase 3b: extension-point carriers

### Task 3b.1: camel-bean classified registration records

**Files:**
- `crates/camel-bean/src/registry.rs` (modified)
- `AGENTS.md` (modified — COMPONENT LANES row)

**Steps:**
1. Change the entry record: `beans: Arc<Mutex<HashMap<String, BeanEntry>>>` where `struct BeanEntry { processor: Arc<dyn BeanProcessor>, requirements: HostRequirements }`; plain `register<B>(&self, ...)` (existing signature, `Result<(), BeanError>`) stores `HostRequirements::Unknown` — caller behavior unchanged.
2. Add `pub fn register_classified<B>(&self, name: impl Into<String>, bean: B, requirements: HostRequirements) -> Result<(), BeanError>` — same `&self` interior-mutability contract and `BeanError::DuplicateName` contract as `register` (NOT `&mut self`, NOT a new error type).
3. Add `pub fn declared_requirements(&self, name: &str) -> HostRequirements` — cloned out from behind the mutex; an unregistered name returns `HostRequirements::Unknown`.
4. Add to AGENTS.md `## COMPONENT LANES` lanes block: `camel-bean | local | cargo test -p camel-bean` (MANDATORY — camel-bean has a `tests/` integration surface, so the sweep blocks without the row).

**Tests:**
- `classified_registration_records_the_declaration`: register_classified("foo", A, none()) → declared_requirements("foo") == none(); plain register("bar", B) → Unknown; declared_requirements("missing") == Unknown. Command: `cargo test -p camel-bean classified_registration_records_the_declaration`. Expected: pass.
- `duplicate_name_still_rejected_for_classified_registration`: register then register_classified same name → `BeanError::DuplicateName`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-bean` exit 0; `cargo clippy -p camel-bean --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0; the AGENTS.md lane row exists so `bash scripts/gates-local.sh` runs the camel-bean lane instead of printing a blocking `NO LANE for camel-bean`.

- [x] 3b.1

### Task 3b.2: language registry declarations; lookup returns recorded declarations

**Files:**
- `crates/camel-processor/src/aggregator.rs` (modified — entry record storage + entry accessors only; no registration API here)
- `crates/camel-core/src/language_registry.rs` (modified — classified install path if the engine installs declarations; plain installs stay Unknown)
- `crates/camel-core/src/context.rs` (modified — lookup wiring + the classified REGISTRATION, which lives in camel-core)

**Steps:**
1. `SharedLanguageRegistry` entry record (2b.2) already carries origin + declaration. REGISTRY OWNERSHIP (binding, same rule as 2b.2): the classified language **registration** lives in `camel-core` — `CamelContext::register_language_classified(...)` beside `register_language` (context.rs:618) — while the entry + origin identity **storage** lives in `camel-processor` (`SharedLanguageRegistry`); **no processor-to-core dependency** may be introduced. `register_language_classified` mirrors `register_language`'s contract exactly: same signature shape, SAME error type (`LanguageRegistryError`, `AlreadyRegistered` on duplicates) — NOT a CamelError; plain `register_language` stores Unknown — caller behavior unchanged. camel-processor exposes only entry accessors for the declaration; it defines no registration method.
2. It is exposed at the same visibility and error path as `CamelContext::register_language` (do not invent a new error mapping); camel-processor gains no `register_language_classified`.
3. Update the context's `NamedExtensions` impl (2b.2): language names now resolve `Registered(entry.declaration)` for custom entries; bean names resolve `Registered(bean registry declaration)` via 3b.1's `declared_requirements`. No name-only classification table exists anywhere (ADR-0103 clarification).
4. A custom entry registered under a built-in spelling NEVER resolves `EngineBuiltIn` — origin is recorded at entry creation, not inferred.

**Tests:**
- `language_registry_records_declarations`: register_language_classified("kql", impl, none()) → entry declaration == none(); plain registration → Unknown; absent → Unresolved; duplicate → `LanguageRegistryError::AlreadyRegistered` (the SAME error variant `register_language` returns). Command: `cargo test -p camel-core --lib language_registry_records_declarations`. Expected: pass.
- `lookup_returns_bean_declaration`: bean registered via register_classified → context lookup resolves its declaration (SPEC R6 binding fixture unit level). Expected: pass.

**Acceptance:**
- `cargo test -p camel-core` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3b.2

### Task 3b.3: route-extension declarations and reset semantics

**Files:**
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified — controller-side breaker fallback reset if applicable)

**Steps:**
1. `with_extension_requirements(HostRequirements)` public setter (field + accessor exist since 2a.3; widen from `pub(crate)` to `pub`).
2. Reset rule: `with_error_handler` sets `extension_requirements = Unknown` (the handler's matchers/on_steps are new code); `with_circuit_breaker` with `config.fallback.is_some()` resets to Unknown; the breaker FALLBACK SIDECAR setter (`circuit_breaker_fallback`, route_definition.rs:795) also resets to Unknown; `with_security_policy`/`with_security_authenticator` reset to Unknown. Doc each reset (spike route_definition.rs:900-925 wording). The DSL needs `with_extension_requirements` cross-crate in 3b.4 — that is why it widens here.
3. Builder-side: nothing declares yet (stays Unknown) — DSL declares in 3b.4.

**Tests:**
- `replacing_the_handler_resets_the_extension_declaration`: route with with_extension_requirements(none()) then with_error_handler(h) → extension_requirements is Unknown. Command: `cargo test -p camel-core --lib replacing_the_handler_resets_the_extension_declaration`. Expected: pass.
- `fallback_carrying_breaker_resets`, `fallback_sidecar_replacement_resets_and_lapses_a_stale_claim` (declare for the main breaker, then replace the sidecar fallback → Unknown again), `security_settings_reset`: same pattern for the remaining setters. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3b.3

### Task 3b.4: DSL declarations for handlers and security

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/src/model.rs` (modified — `SecurityCompileContext` lives here; camel-dsl is the only other crate this task touches)

**Steps:**
1. DSL error-handler lowering: setters that reset the claim come FIRST; then accumulate the claims of ALL extensions actually present and install ONE union via `with_extension_requirements` after every resetting setter (order at compile.rs:351-389 matters — the union is computed from the lowered artifacts, not from authoring order).
2. Inline `on_steps` pipelines are composed into an opaque `SyncBoxProcessor` (error_handler.rs:199,311) — their steps are NOT visible to the walker after lowering, so compute the on_steps claim BEFORE composition (the union of what the declarative steps need) and never mark the opaque result pure; an opaque composition with unresolvable needs stays Unknown.
3. Security: `SecurityCompileContext::with_authenticator_requirements(HostRequirements)` (default Unknown); DSL declares the built-in roles/scopes policies as needing nothing by folding them into the same extension union; `ref`/`wasm`/`permission` policies stay Unknown (registry-resolved). When BOTH a policy and an authenticator are present, both requirements land in the union — pin with a test.
4. Circuit-breaker fallbacks: the DSL declarative fallback and any canonical path producing the same fallback contribute their walked needs to the union (the sidecar claim resets on replacement per 3b.3).
5. Rust builder: handler parity is achieved by EXPLICITLY vouching after installing the handler (`with_extension_requirements`) — plain builder closures are never silently admitted.

**Tests:**
- `dsl_builtin_security_policy_declares_nothing`: YAML route with a roles policy on a restricted profile **that allows the fixture's from-scheme** (e.g. consumer schemes `["direct"]` for a `from direct://in` fixture — a bare restricted profile rejects every consumer scheme and would fail this fixture for the wrong reason) → passes host admission. Command: `cargo test -p camel-dsl dsl_builtin_security_policy_declares_nothing`. Expected: pass.
- `registry_resolved_security_policy_stays_unknown`: route with a `ref` policy → unclassified rejection on the restricted profile. Expected: pass.
- `authenticator_requirements_reach_the_check`: compile context with `with_authenticator_requirements(of([BlockingExecution]))` on a profile without it → violation names BlockingExecution at the security extension location. Expected: pass.
- `policy_and_authenticator_requirements_union`: both present → ONE union covering both needs; removing either setter resets and re-declares correctly. Expected: pass.
- `opaque_on_steps_is_never_vouched_pure`: an on_steps pipeline whose needs cannot be resolved yields Unknown (unclassified rejection), not a silent pass. Expected: pass.

**Acceptance:**
- `cargo test -p camel-dsl -p camel-core` exit 0; `cargo clippy -p camel-dsl -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3b.4

### Task 3b.5: the global-error-handler carrier

**Files:**
- `crates/camel-core/src/lifecycle/adapters/route_controller.rs` (modified)
- `crates/camel-core/src/context.rs` (modified — public setter routes through the actor)
- `crates/camel-core/src/lifecycle/adapters/controller_actor.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/controller_actor_commands.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified)
- `crates/camel-core/src/host_profile.rs` (modified)
- `crates/camel-core/tests/global_handler_carrier_test.rs` (new)

**Steps:**
1. Install config AND declaration together through the existing actor path (`context.rs:491` → `controller_actor_commands.rs:704` → `controller_actor.rs:276` → `route_controller.rs:436`): additive `set_error_handler_classified(config, requirements)` at the context level, threaded as a new actor command; the plain `set_error_handler(config)` resets the stored declaration to Unknown (replacement lapses the old declaration).
2. The EFFECTIVE handler (route handler `or_else` global, route_compiler_ext.rs:768-771 and route_controller.rs:674) participates in the SINGLE validation at each real admission seam from 2b.3: the managed-build hook and the compile-only hook each run one complete check — local violations AND inherited global-handler violations (only when the route has NO own handler) are combined into ONE `HostCapabilityError` BEFORE the seam returns (no late second hook that would miss managed routes or drop inherited violations on early rejection). Inherited violations keep the route id and carry the `global_error_handler...` location prefix; `validate_error_handler_capabilities(route_id, …)` feeds the inherited part (the seam passes the admitted route's id; the helper emits the `global_error_handler...` prefixes itself).
3. Routes WITH their own handler never consult the global declaration.

**Tests:**
- `global_carrier_consulted_only_when_relied_upon` (SPEC R6 s4): host installs a classified global handler that WOULD fail (needs an unprovided capability); routes use `from direct://in` on a profile with consumer schemes `["direct"]`; a route WITH its own handler passes; a route WITHOUT its own handler fails against the global declaration. Expected: pass.
- `set_error_handler_resets_the_declaration` (design 3b): classified global handler needs nothing → inheriting route passes; `set_error_handler(new_config)` without a new declaration → the same route is rejected as unclassified. Command: `cargo test -p camel-core --test global_handler_carrier_test`. Expected: pass.
- `classified_inert_global_passes`: classified global needing nothing, profile with consumer schemes `["direct"]` → inheriting route passes. Expected: pass.
- `one_rejection_reports_local_and_inherited_violations` (SPEC R5 s3): route needing an unprovided capability AND relying on a failing global → ONE error, two violations, distinct locations — asserted through BOTH admission seams (registration via `add_route_definition` and direct compilation through the 2b.3 DIRECT-COMPILATION SEAM: `RouteControllerHandle` captured via `CamelContextBuilder::with_execution_factory` returning the normal `RuntimeExecutionAdapter`, then the handle's public `compile_route_definition` on the profiled context — no new API), not only the validator unit level. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core` exit 0; `cargo clippy -p camel-core --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0.

- [x] 3b.5

### Task 3b.6: binding fixtures, stale-declaration and language fixtures

**Files:**
- `crates/camel-core/tests/registry_binding_test.rs` (new)
- `crates/camel-dsl/tests/host_capability_parity_test.rs` (modified)

**Steps:**
1. Fixture `declaration_follows_the_registry_entry` (SPEC R6 s2): the SAME `HostProfile` value (`restricted("t")` with consumer schemes `["direct"]` and no capabilities) installed on two contexts; context 1 `register_classified("foo", bean_A, none())` and context 2 plain `register("foo", bean_B)` — both beans RESOLVABLE (a real `BuilderStep::Bean { name: "foo", method }` step with a bean whose method resolves, not a producer URI) → accepted in 1, rejected as unclassified in 2, with exact violation counts (one unclassified violation at the bean step location). (No duplicate registration: two contexts, two registries.)
2. Fixture `unregistered_bean_is_unknown`: `BuilderStep::Bean` referencing `missing` on the restricted profile → exactly one unclassified rejection at the bean step.
3. Fixture `hot_reload_reads_the_live_registry` (PUBLIC reload path — `execute_reload_actions`): on an ALREADY-BUILT context 1, register a new plain bean under a different name and prepare a route using it via the reload `Add` action → rejected (proves admission reads the live registry, not a build-time snapshot); register a CLASSIFIED bean (`register_classified("late", C, none())`) on the already-built context and prepare a route using it → prepare SUCCEEDS (a snapshot implementation would have recorded Unknown and rejected — this is the discriminating direction); then prepare of the same route against a rebuilt registry where the bean is re-registered plain → rejects (no stale inheritance from context 1's declaration). The rebuilt-registry leg MUST re-register the **same bean name (`foo`) in both hosts** — host 1 `register_classified("foo", A, none())`, the rebuilt host plain `register("foo", B)` with the bean resolvable — so the rejection can only come from the plain (Unknown) declaration and a missing bean cannot satisfy it (assert the violation is the unclassified rejection at the bean step, not an unresolved-name path).
4. Fixture `custom_language_declaration`: explicit registry WITHOUT the jsonpath built-in; SETUP GUARD asserts `lookup.resolve(Language, "jsonpath") == Unresolved` (the fixture runs in the `-p camel-dsl` lane where `lang-jsonpath` is off; if the guard fails under feature unification the fixture fails loudly, never silently); register a custom `jsonpath` impl with declaration `of([BlockingExecution])` (a declaration the built-in jsonpath rule could never produce — proof the DECLARATION was used, not the spelling) → rejected on a profile without BlockingExecution, admitted on a profile with it; plain registration → rejected as unclassified; absent name → Unknown; engine `simple` keeps engine rules via a real `${date:...}` expression vs a plain simple expression (no substring predicate — the engine rule matches the actual date function).
5. Fixture `handler_parity_admits_pure_dsl_and_builder_vouches` (handler parity joins the fixtures): route-local error handler (pure DSL handler) on YAML/JSON/Rust builder → same verdict (admitted — the Rust builder variant vouches explicitly per 3b.4); canonical v2 still rejects it with its existing error. Arrange: the same route-local-handler route authored YAML, JSON and Rust builder (builder installs the handler then calls `with_extension_requirements`), plus the canonical v2 form; Act: admit each through `add_route_definition`; Assert: YAML/JSON/builder are admitted with no host-capability violation, canonical v2 fails with its EXISTING route-local-error-handler error (not a host-capability error).
6. Documentation carriers (ADR-0090 disposition + glossary): update `CONTEXT-MAP.md` Key Terms (Host capability, Host profile entries) and the Architecture Decisions list (ADR-0103), plus the `CONTEXT.md` glossary lines of the crates whose public surface changed — one line each naming the new surface. Verify with `cargo xtask lint-context-citations` and `cargo xtask lint-doc-links`.

**Files (step 6, docs):**
- `CONTEXT-MAP.md` (modified)
- `crates/camel-api/CONTEXT.md`, `crates/camel-core/CONTEXT.md`, `crates/camel-bean/CONTEXT.md`, `crates/camel-dsl/CONTEXT.md`, `crates/camel-builder/CONTEXT.md` (modified)

**Tests:** the five named fixtures — `declaration_follows_the_registry_entry`, `unregistered_bean_is_unknown`, `hot_reload_reads_the_live_registry` (camel-core, `crates/camel-core/tests/registry_binding_test.rs`) and `custom_language_declaration`, `handler_parity_admits_pure_dsl_and_builder_vouches` (camel-dsl, `crates/camel-dsl/tests/host_capability_parity_test.rs`); commands `cargo test -p camel-core --test registry_binding_test` and `cargo test -p camel-dsl --test host_capability_parity_test`. Expected: pass.

**Acceptance:**
- `cargo test -p camel-core -p camel-dsl -p camel-bean` exit 0; `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exit 0; `cargo clippy -p camel-core -p camel-dsl -p camel-bean --all-targets -- -D warnings` exit 0; `cargo fmt --check --all` exit 0; `cargo xtask lint-context-citations` exit 0; `cargo xtask lint-doc-links` exit 0; phase-declaration sweep: `bash scripts/gates-local.sh` exit 0 (with `CARGO_TARGET_DIR` exported; network/docs-toolchain gates per its defaults are CI's); `openspec validate host-capability-contracts --type change --json` valid. PARK EVIDENCE FORMAT (every phase park): the phase's lane commands with exact clippy flags, the hex test command, `SHA + command + exit status + executed-test-count` per fixture run, and the current blessing hash.

- [x] 3b.6
