# Tasks: destination-guard-backstop

Single-phase plan (design.md has no `## Phases` section). Red-first discipline: Task 1.2
writes every new test and records red evidence BEFORE any guard implementation lands
(Tasks 1.3+). Binding conditions C3–C7 from the e_opus cap-exception approval
(`.opencode/fleet/inbox/reference/ruling-eopus-709-713-2026-12-12.md`, section 713) are
owned by tasks 1.5/C3, 1.3/C4, 1.7/C5+C6, 1.2/C7.

Environment for every task: worktree
`/home/shared/rust-camel-worktrees/destination-guard-backstop`;
`export CARGO_TARGET_DIR=/home/shared/tmp/destination-guard-backstop/target`,
`export TMPDIR=/home/shared/tmp`, `export SCCACHE_CACHE_SIZE=12G`.

## Task 1.1 — Move the classifier to camel-core (no behavior change)

**Files**
- `crates/camel-core/src/destination_template.rs` (new — moved verbatim from
  `crates/camel-dsl/src/destination_template.rs`)
- `crates/camel-core/src/lib.rs` (modified — add `pub mod destination_template;` next
  to the other top-level `pub mod` declarations)
- `crates/camel-dsl/src/destination_template.rs` (deleted)
- `crates/camel-dsl/src/lib.rs` (modified — remove `mod destination_template;`)
- `crates/camel-dsl/src/compile.rs` (modified — `guard_static_destination` and the
  `crate::destination_template::` references now resolve through
  `camel_core::destination_template::`)
- `crates/camel-dsl/src/compile.rs` test module (modified — receives the relocated
  `escaped_runtime_token_still_rejected` test)

**Steps**
1. Copy `crates/camel-dsl/src/destination_template.rs` to
   `crates/camel-core/src/destination_template.rs` byte-for-byte, then apply exactly
   two visibility changes: every `pub(crate)` visibility keyword becomes `pub` (items:
   `TemplateToken`, `runtime_template_token`,
   `destination_rejection_error`; doc comments unchanged), AND the module-private
   helper `fn text(&self)` becomes `pub(crate) fn text(&self)` — the compile-boundary
   renderer in Task 1.3 needs the token text and this is the recorded deviation from
   "verbatim" (no signature or behavior change).
2. In the moved file's `#[cfg(test)] mod tests`, delete the single test
   `escaped_runtime_token_still_rejected` (it calls
   `crate::env_interpolation::interpolate_env_with`, which exists only in camel-dsl).
   All other tests move untouched.
3. Add `pub mod destination_template;` to `crates/camel-core/src/lib.rs`.
4. Delete `crates/camel-dsl/src/destination_template.rs` and its
   `mod destination_template;` declaration in `crates/camel-dsl/src/lib.rs`.
5. In `crates/camel-dsl/src/compile.rs`, replace the two
   `crate::destination_template::` references inside `guard_static_destination` with
   `camel_core::destination_template::`, AND update the intra-doc link in the
   `guard_static_destination` doc comment (`[`crate::destination_template`]` at
   compile.rs:2652) to `[`camel_core::destination_template`]` — otherwise the
   `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-dsl` gate fails on the dangling
   link.
6. Add the relocated escape test to the existing test module in
   `crates/camel-dsl/src/compile.rs`, verbatim from step 2, unchanged in semantics:
   it interpolates `"seda:x/$${header.x}"` via
   `crate::env_interpolation::interpolate_env_with` with a never-matching lookup,
   asserts the interpolated text contains `"${header.x}"`, then asserts
   `camel_core::destination_template::runtime_template_token` classifies it as
   `Namespace { class: "header", token: "${header.x}" }`.

**Tests**
- name: `rejects_header_scoped` (and every other surviving moved unit test)
  - setup: moved file in camel-core, module declared pub.
  - action: `cargo test -p camel-core --lib destination_template`
  - assert: all moved classifier unit tests pass in camel-core.
  - expected: green immediately after the move (pure refactor).
- name: `escaped_runtime_token_still_rejected`
  - setup: test relocated into camel-dsl compile tests.
  - action: `cargo test -p camel-dsl escaped_runtime_token_still_rejected`
  - assert: passes; the DSL escape path still classifies the post-interpolation token.
  - expected: green immediately after the move.
- name: all mission-705 DSL document tests
  - action: `cargo test -p camel-dsl`
  - assert: every existing test passes unchanged (document-level guard behavior is
    byte-identical; error strings identical).

**Acceptance**
- `cargo test -p camel-core --lib destination_template` exits 0.
- `cargo test -p camel-dsl` exits 0 with zero changed assertions.
- `cargo clippy -p camel-core -- -D warnings` and
  `cargo clippy -p camel-dsl -- -D warnings` exit 0.
- `cargo fmt --check` exits 0 on both crates.
- No NEW visible behavior: `git diff` on camel-dsl compile.rs touches only import
  paths and the relocated test.

- [x] 1.1

## Task 1.2 — RED task: write every new test, record red evidence (C7)

Write the tests below against the FINAL expected behavior. They must compile against
today's APIs and FAIL today (rejection tests fail because the route loads/registers;
clean-accept tests may already pass — record them as such). Append every failure text
to `/home/shared/tmp/destination-guard-backstop/red-evidence.log` (outside the
worktree so the tree stays clean; `TMPDIR` already points at `/home/shared/tmp`),
grouped by surface, one header line per surface:
`RED <test name>: <first failing assertion line>`. Do NOT implement any guard code in
this task.

**Files**
- `crates/camel-core/Cargo.toml` (NOT touched in this task)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs` test module
  (modified — 6 new tests, see below)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/transforms.rs` test module
  (modified — 2 new tests)
- `crates/camel-core/tests/runtime_commands_test.rs` (modified — 5 new tests)
- `crates/camel-dsl/src/compile.rs` test module (modified — 6 new tests)
- `crates/camel-builder/Cargo.toml` (modified — `[dev-dependencies]` gains
  `camel-component-file.workspace = true`; nothing else)
- `crates/camel-builder/tests/destination_guard_test.rs` (new — 14 tests)
- `/home/shared/tmp/destination-guard-backstop/red-evidence.log` (new, outside the
  worktree)

**Core compile-level tests** (harness: copy the minimal `Component`/`Endpoint` +
`CompilationContext` setup already used by the tests in
`step_compilers/endpoints.rs`; registry registers `EndpointsCompiler` and
`TransformsCompiler`). Every rejection URI below is component-invalid on purpose: the
guard fires BEFORE component resolution, so no component needs to resolve it; on the
red baseline the compile fails with a component/URI error instead, which is the
recorded red.

In `endpoints.rs` tests (harness: register the mock-scheme component the file's tests
already provide — `TaggedComponent { scheme: "mock" }`, endpoints.rs:681-733 — into
the `CompilationContext`'s component context, so `mock:` URIs RESOLVE on the red
baseline and every rejection test records SILENT ACCEPTANCE per design.md's
red-first discipline):
- `compile_rejects_templated_to_uri` — `BuilderStep::To("mock:x/${header.id}")`
  via `registry.compile_step`; assert the error string contains `mock:x/${header.id}`,
  `namespace 'header'`, `routing_slip`, `recipient_list`, and `step 'to'`. (Red
  baseline: compile succeeds silently — the URI resolves on the mock-scheme component.)
- `compile_rejects_templated_layered_to_uri` — same shape with
  `BuilderStep::LayeredTo { uri: "mock:x/${header.id}".into(), factory:
  LayerFactory::new(tower::limit::ConcurrencyLimitLayer::new(4)) }` — the exact
  construction the existing layered test in `endpoints.rs` (the
  `layered_to_compiles_with_to_parity` test) uses; assert the same fragments with
  `step 'to_layered'`.
- `compile_rejects_templated_wire_tap_uri` — `BuilderStep::WireTap { uri:
  "mock:x/${body}" }`; assert `namespace 'body'`, `a wire tap is a side
  send`, both alternatives, `step 'wire_tap'`.
- `compile_rejects_templated_skip_to_target` — clean authored `BuilderStep::To("mock:entry")`
  with `InterceptRules::new(vec![InterceptRule { uri: "mock:entry".into(), action:
  InterceptAction::SkipTo { uri: "mock:x/${header.id}".into() } }]).unwrap()`
  in the context (intercept targets MUST start with `mock:` —
  `crates/camel-core/src/intercept.rs` validates that, so the spec's
  `mock:x/${header.id}` URI is used verbatim); assert the error names
  `mock:x/${header.id}`, `namespace 'header'`, both alternatives, `step 'to'` (the
  SUBSTITUTED target is guarded). (Red baseline: the substituted target resolves
  silently on the mock-scheme component.)
- `compile_rejects_templated_divert_real_leg` — authored
  `BuilderStep::To("mock:entry/${header.id}")` under `InterceptAction::DivertCopyTo {
  uri: "mock:tap".into() }`; assert the error names the real leg
  `mock:entry/${header.id}`, `namespace 'header'`, both alternatives, `step 'to'`.
- `compile_rejects_templated_divert_copy_leg` — authored clean
  `BuilderStep::To("mock:entry")` under `InterceptAction::DivertCopyTo { uri:
  "mock:tap/${body}".into() }` (spec's copy-leg URI); assert the error names
  `mock:tap/${body}`, `namespace 'body'`, `a wire tap is a side send`, both
  alternatives, `step 'wire_tap'`. (Red baseline: both legs resolve silently.)

In `transforms.rs` tests (NEW `#[cfg(test)] mod tests`; these two keep
`unknown-scheme:` URIs ON PURPOSE, documented in each test's doc comment: the
minimal core test scope has no polling-capable component, so the red baseline here
records the WRONG-ERROR text (`ComponentNotFound` / pollEnrich polling error) — this
proves guard-before-resolution ordering at the unit level, while the BUILDER
poll_enrich test (file-based, silent acceptance on main) carries the design's
silent-acceptance red for that surface; `BuilderStep::Enrich`/`PollEnrich` fields are
`{ uri: String, strategy: Option<String>, timeout_ms: Option<u64> }`, constructed
with `strategy: None` — the guard fires before `resolve_enrichment_strategy`, so
`None` is never resolved):
- `compile_rejects_templated_enrich_uri` — `BuilderStep::Enrich { uri:
  "unknown-scheme:x/${header.id}".into(), strategy: None, timeout_ms: None }`; assert
  `step 'enrich'`, `enrichment merges the reply`, `namespace 'header'`, both
  alternatives.
- `compile_rejects_templated_poll_enrich_uri` — `BuilderStep::PollEnrich { uri:
  "unknown-scheme:x/${header.id}".into(), strategy: None, timeout_ms: Some(100) }`;
  assert `step 'poll_enrich'`, `enrichment merges the reply`, `namespace 'header'`,
  both alternatives. (The guard fires before `parse_uri`, so no polling component is
  needed; on the red baseline the error is the component/polling error instead.)

**Canonical live tests** in `crates/camel-core/tests/runtime_commands_test.rs`
(harness copied from the file's own
`register_route_accepts_advanced_canonical_steps` at runtime_commands_test.rs:750-778:
`Arc<Mutex<Registry>>` with `TimerComponent::new()` AND `MockComponent::new()`
registered; `spawn_controller_actor(DefaultRouteController::with_languages(...,
simple_languages(), NoopPlatformService::default()))`;
`Arc<RuntimeBus>` from `RuntimeBus::new(InMemoryRouteRepository::default(),
InMemoryProjectionStore::default(), InMemoryEventPublisher::default(),
InMemoryCommandDedup::default()).with_execution(Arc::new(RuntimeExecutionAdapter::new(controller.clone())))`;
`controller.set_runtime_handle(...)`; register via `runtime.execute(RuntimeCommand::RegisterRoute{...})`;
read the aggregate via `runtime.repo().load(route_id)` — `RuntimeBus` owns `.repo()`;
do NOT go through `CamelContext::runtime()`, which is `Arc<dyn RuntimeHandle>` and
has no `repo()`):
- `canonical_register_rejects_templated_to_with_persisted_failure` — spec:
  `CanonicalRouteSpec` with route_id `"guard-to"`, from `"timer:tick"`, step
  `CanonicalStepSpec::To { uri: "mock:x/${header.id}".into() }`. WHEN executed via
  `RuntimeCommand::RegisterRoute`. THEN the returned error contains
  `mock:x/${header.id}`, `namespace 'header'`, `routing_slip`, `recipient_list`; AND
  the aggregate loaded from `repo().load("guard-to")` matches
  `RouteRuntimeState::Failed(text)` with `text` containing the same four fragments
  (C7: persisted, not just returned).
- `canonical_register_rejects_templated_wire_tap` — step
  `CanonicalStepSpec::WireTap { uri: "mock:x/${body}".into() }`; returned error
  contains `namespace 'body'`, `a wire tap is a side send`, both alternatives.
- `canonical_register_accepts_clean_to` — `CanonicalStepSpec::To { uri:
  "mock:clean-canonical".into() }`; registration returns Ok (start NOT required).
- `canonical_register_redacts_credential_uri_sentinels` (C7 sentinel A) — step
  `CanonicalStepSpec::To { uri:
  "mock://user:s3cret-sentinel@host/x/${header.id}?authPassword=top-secret-sentinel".into() }`.
  DELIBERATE MATERIALIZATION of spec.md's http-shaped sentinel URI: the harness has
  no http component and the guard fires before endpoint creation, so the `mock://`
  scheme carries the same userinfo+query redaction properties through
  `redact_url` (record this in the test's doc comment).
  The returned error contains `namespace 'header'` and both alternatives but contains
  NEITHER `s3cret-sentinel` NOR `top-secret-sentinel`; the persisted
  `RouteRuntimeState::Failed(text)` also contains neither sentinel while still naming
  the class and alternatives. (On the red baseline this test fails because
  registration is either Ok or fails with a different message.)
- `canonical_register_redacts_captured_token_sentinels` (C7 sentinel B) — step
  `CanonicalStepSpec::To { uri: "mock:x/{{id?authPassword=leaked-sentinel".into() }`
  (the unterminated `{{` starts before the `?`, so the classifier's mustache token
  runs to the end of the URI and swallows the query credential); the returned error
  and the persisted Failed text contain `mustache placeholder` and both alternatives
  but NOT `leaked-sentinel`, and the rendered token field is `[redacted]`.

**DSL document tests** in `crates/camel-dsl/src/compile.rs` test module (reuse the
existing `destination_doc` helper; add a sibling
`fn destination_error_handler_doc(error_handler_yaml: &str) -> String` producing
`routes:\n  - id: destination-guard-eh\n    from: "direct:in"\n    error_handler:\n{error_handler_yaml}`
with the supplied lines indented 6 spaces — the same document shape
`crates/camel-dsl/src/yaml.rs::test_parse_yaml_to_declarative_parses_on_exceptions`
parses, i.e. `      dead_letter_channel: "..."` and clauses as
`      on_exceptions:\n        - kind: "Io"\n          handled_by: "..."`):
- `error_handler_document_rejects_templated_dead_letter_channel` — doc with
  `error_handler:\n      dead_letter_channel: "kafka:dlq/${header.id}"`; assert
  `crate::yaml::parse_yaml` errors with a message containing
  `step 'dead_letter_channel'`, `kafka:dlq/${header.id}`, `namespace 'header'`,
  `routing_slip`, `recipient_list`.
- `error_handler_document_accepts_clean_dead_letter_channel` — doc with
  `dead_letter_channel: "log:clean-dlc"`; parse succeeds.
- `error_handler_document_rejects_templated_handled_by` — doc whose error handler is
  `on_exceptions:\n        - kind: "Io"\n          handled_by:
  "seda:x/${exception.message}"`; assert the message contains
  `step 'handled_by'`, `seda:x/${exception.message}`, `namespace 'exception'`, both
  alternatives.
- `error_handler_document_accepts_clean_handled_by` — same clause with
  `handled_by: "mock:clean-handled"`; parse succeeds.
- `templated_from_uri_stays_legal` (spec scenario: templated `from:` is not rejected
  by this guard) — doc with `from: "direct:${header.id}"` and a clean
  `- to: "log:info"` step; `crate::yaml::parse_yaml` succeeds (passes on the red
  baseline too — anti-false-positive pin, not a red test).
- `destination_jsonpath_delegate_stays_legal` (spec scenario: language delegates are
  not rejected) — doc with `- to: "seda:x/${jsonpath:$.a}"`; parse succeeds (passes on
  the red baseline too).

**Builder tests** in `crates/camel-builder/tests/destination_guard_test.rs`
(harness: `camel_core::CamelContext::builder().build().await.unwrap()`;
`ctx.register_component(MockComponent::new())`;
`ctx.register_component(camel_component_file::FileComponent::new())` only in the two
poll_enrich tests; follow the import style of `camel-builder/tests/log_eip_test.rs`;
EVERY `RouteBuilder` chain MUST call `.route_id("...")` — `build()` errors without
one (`camel-builder/src/lib.rs:1037-1045`) — and every chain starts
`RouteBuilder::from("direct:in")`; the layer for `to_layered` uses
`tower::limit::ConcurrencyLimitLayer::new(1)` exactly as
`camel-builder/tests/parameters_builder_tests.rs` does). Every rejection test uses
`ctx.add_route_definition(route).await` and asserts the error message fragments; every
accept test asserts the call returns Ok:
- `builder_to_rejects_templated_uri_at_registration` — `.to("mock:x/${header.id}")`;
  error contains `mock:x/${header.id}`, `namespace 'header'`, `routing_slip`,
  `recipient_list`, `step 'to'`.
- `builder_to_accepts_clean_uri_at_registration` — `.to("mock:clean-builder")`; Ok.
- `builder_to_layered_rejects_templated_uri_at_registration` —
  `.to_layered("mock:x/${header.id}", ConcurrencyLimitLayer::new(1))`; error contains
  the URI, `namespace 'header'`, both alternatives, `step 'to_layered'`.
- `builder_to_layered_accepts_clean_uri_at_registration` —
  `.to_layered("mock:clean-layered", ConcurrencyLimitLayer::new(1))`; Ok.
- `builder_wire_tap_rejects_templated_uri_at_registration` —
  `.wire_tap("mock:x/${body}")`; error contains `namespace 'body'`,
  `a wire tap is a side send`, both alternatives.
- `builder_wire_tap_accepts_clean_uri_at_registration` — `.wire_tap("mock:clean-tap")`; Ok.
- `builder_enrich_rejects_templated_uri_at_registration` — `.enrich("mock:x/${header.id}")`;
  error contains `namespace 'header'`, `enrichment merges the reply`, both
  alternatives, `step 'enrich'`.
- `builder_enrich_accepts_clean_uri_at_registration` — `.enrich("mock:clean-enrich")`; Ok.
- `builder_poll_enrich_rejects_templated_uri_at_registration` — with
  `FileComponent` registered,
  `.poll_enrich(format!("file:{}", std::env::temp_dir().join("dgb-poll-reject/p-${header.id}").display()), 100)`;
  error contains `namespace 'header'`, `enrichment merges the reply`, both
  alternatives, `step 'poll_enrich'` (on the red baseline this URI REGISTERS
  silently — file endpoint + polling consumer both succeed — which is exactly the red
  to record).
- `builder_poll_enrich_accepts_clean_file_uri_at_registration` — with
  `FileComponent` registered,
  `.poll_enrich(format!("file:{}", std::env::temp_dir().join("dgb-poll-clean").display()), 100)`;
  Ok.
- `builder_dead_letter_channel_rejects_templated_uri` —
  `.dead_letter_channel("mock:dlq/${header.id}")`; error contains
  `step 'dead_letter_channel'`, `mock:dlq/${header.id}`, `namespace 'header'`, both
  alternatives.
- `builder_dead_letter_channel_accepts_clean_uri` —
  `.dead_letter_channel("mock:clean-dlc")`; Ok.
- `builder_on_exception_handled_by_rejects_templated_uri` —
  `.on_exception(|_| true).handled_by("mock:x/${exception.message}").end_on_exception()`;
  error contains `step 'handled_by'`, `mock:x/${exception.message}`,
  `namespace 'exception'`, both alternatives.
- `builder_on_exception_handled_by_accepts_clean_uri` — same with
  `handled_by("mock:clean-handled")`; Ok.

**Steps**
1. Add the `camel-component-file.workspace = true` line under
   `[dev-dependencies]` in `crates/camel-builder/Cargo.toml` (workspace dependency
   already exists; dev-only, per C6).
2. Write the 8 core compile-level tests, 5 canonical live tests, 6 DSL document tests,
   14 builder tests exactly as specified above.
3. `export TMPDIR=/home/shared/tmp`; run, in order, and append ALL output to
   `/home/shared/tmp/destination-guard-backstop/red-evidence.log`:
   - `cargo test -p camel-core --lib compile_rejects 2>&1 | tee -a /home/shared/tmp/destination-guard-backstop/red-evidence.log`
   - `cargo test -p camel-core --test runtime_commands_test canonical_register 2>&1 | tee -a /home/shared/tmp/destination-guard-backstop/red-evidence.log`
   - `cargo test -p camel-dsl -- error_handler_document templated_from_uri_stays_legal destination_jsonpath_delegate_stays_legal 2>&1 | tee -a /home/shared/tmp/destination-guard-backstop/red-evidence.log` (all 6 DSL tests: 2 rejections + 4 pins)
   - `cargo test -p camel-builder --test destination_guard_test 2>&1 | tee -a /home/shared/tmp/destination-guard-backstop/red-evidence.log`
4. From the log, write one summary line per REJECTION surface into `red-evidence.log`
   under a `## RED SUMMARY` heading, each line:
   `RED <test name>: <the failing assertion or the wrong-error text>`. There are 21
   rejection tests: 8 core compile-level (6 endpoints + 2 transforms), 4 canonical
   (templated to with persisted text, templated wire_tap, credential sentinel,
   captured-token sentinel), 2 DSL document (dead_letter_channel, handled_by), 7
   builder (to, to_layered, wire_tap, enrich, poll_enrich, dead_letter_channel,
   handled_by). The 12 accept/pin tests (1 canonical, 4 DSL, 7 builder) may already
   pass — record them as `PIN <test name>: green on baseline`.
5. `git add` the test files and Cargo.toml; commit
   `test(destination-guard-backstop): red-first tests for guard surfaces (rc-811ii)`.
   `red-evidence.log` lives OUTSIDE the worktree (/home/shared/tmp/destination-guard-backstop/) so the tree stays clean.

**Acceptance**
- Every rejection test above FAILS on the current code with the recorded reason;
  `red-evidence.log` contains a `## RED SUMMARY` line for each of the 21 rejection
  surfaces and a `PIN` line for each of the 12 accept/pin tests.
- `cargo test -p camel-builder --test destination_guard_test` compiles (dev-dep
  present) and runs to completion with failures, not compile errors.
- `cargo clippy -p camel-builder -- -D warnings` exits 0.
- No guard implementation exists yet: `git diff` shows only test files, the builder
  Cargo.toml dev-dep line, and the evidence log lives outside the worktree.

- [x] 1.2

## Task 1.3 — Core guard helper with redaction rendering (C4)

**Files**
- `crates/camel-core/src/lifecycle/adapters/step_compilers/mod.rs` (modified — adds
  `pub(super) fn guard_static_destination(step: &str, uri: &str) -> Result<(), CamelError>`
  plus a private rendering helper and a unit-test module)

**Steps**
1. Add to `step_compilers/mod.rs`, next to `resolve_send`:
   ```rust
   pub(super) fn guard_static_destination(step: &str, uri: &str) -> Result<(), CamelError>
   ```
   Behavior: run `crate::destination_template::runtime_template_token(uri)`;
   on `Some(token)` return the rendered error (step 2); on `None` return `Ok(())`.
2. Rendering (private `fn render_rejection(step: &str, uri: &str, token:
   &TemplateToken) -> CamelError`):
   - `let redacted_uri = camel_api::redact::redact_url(uri);`
   - token display text: `redacted_uri.contains(token.text())` ? the token's own text
     : `"[redacted]"`;
   - build the display token as a NEW `TemplateToken` variant of the same kind
     (`Namespace { token: display, class }` / `Mustache { token: display }`) and call
     `crate::destination_template::destination_rejection_error(step,
     &redacted_uri, &display_token)`.
   Classification always runs on the RAW uri; only rendering is redacted.
3. Unit tests in the same file's test module:
   - `guard_message_is_byte_identical_for_credential_free_uris` (C4): for
     `"mock:x/${header.id}"` and `"mock:x/${body}"`, assert the string from
     `guard_static_destination` equals
     `crate::destination_template::destination_rejection_error(step, uri,
     &crate::destination_template::runtime_template_token(uri).unwrap()).to_string()`
     — the raw builder output the DSL surface produces.
   - `guard_renders_credential_uri_redacted`: for
     `"mock://user:s3cret-sentinel@host/x/${header.id}?authPassword=top-secret-sentinel"`,
     the error string contains `namespace 'header'`, both alternatives, and neither
     sentinel.
   - `guard_renders_captured_token_redacted`: for
     `"mock:x/{{id?authPassword=leaked-sentinel"`, the error string contains `mustache
     placeholder`, both alternatives, `[redacted]`, and not `leaked-sentinel`.

**Tests** — the three unit tests above; the Task 1.2 call-site tests stay red here
(their green lands in Task 1.4, see Acceptance):
- command: `cargo test -p camel-core --lib -- guard_message guard_renders`
- assert: all three rendering unit tests pass.
- command: `cargo test -p camel-core --lib compile_rejects`
- assert: exits NONZERO — still red by design (call sites are Task 1.4; see
  Acceptance).

**Acceptance**
- `cargo test -p camel-core --lib --features test-support -- --skip compile_rejects`
  exits 0 (everything else green — the call sites land in Task 1.4;
  `--features test-support` is lane-mandatory per AGENTS.md).
- `cargo test -p camel-core --lib --features test-support compile_rejects` exits
  NONZERO with exactly the eight `compile_rejects_*` failures from Task 1.2 (their
  red remains recorded, now failing on the rendered guard helper path only for
  call-site absence).
- The three rendering unit tests pass.
- `cargo clippy -p camel-core -- -D warnings` exits 0; `cargo fmt --check` exits 0.

- [x] 1.3

## Task 1.4 — Wire the guard call sites at the compile boundary

**Files**
- `crates/camel-core/src/lifecycle/adapters/step_compilers/endpoints.rs` (modified —
  4 guard insertions)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/transforms.rs` (modified —
  2 guard insertions)
- `crates/camel-core/src/lifecycle/adapters/route_compiler_ext.rs` (modified — 2 guard
  insertions)

**Steps**
1. `endpoints.rs`:
   - `compile_to`: FIRST statement, before the `resolve_send` match:
     `super::guard_static_destination("to", uri)?;`
   - `compile_to_layered`: FIRST statement:
     `super::guard_static_destination("to_layered", uri)?;`
   - `compile_divert`: BOTH guards as the FIRST TWO statements, BEFORE
     `resolve_send(ctx, real_uri)?` (so no endpoint resolution happens for either leg
     until both URIs are clean):
     `super::guard_static_destination("to", real_uri)?;` then
     `super::guard_static_destination("wire_tap", copy_uri)?;`
   - the `BuilderStep::WireTap` arm: FIRST statement,
     `super::guard_static_destination("wire_tap", &uri)?;`
2. `transforms.rs`:
   - `Enrich` arm: FIRST statement, `super::guard_static_destination("enrich", &uri)?;`
   - `PollEnrich` arm: FIRST statement,
     `super::guard_static_destination("poll_enrich", &uri)?;`
3. `route_compiler_ext.rs` `resolve_error_handler`: guard EVERYTHING at the TOP of
   the function, before ANY producer resolution —
   - first: if `let Some(ref uri) = config.dlc_uri`, run
     `guard_static_destination("dead_letter_channel", uri)?;`
   - then: a first pass over `config.policies` running
     `guard_static_destination("handled_by", uri)?;` for every `policy.handled_by`
     that is `Some(uri)`
   - only then the existing dlc/policy resolution code runs unchanged (import path:
     `crate::lifecycle::adapters::step_compilers::guard_static_destination` —
     `pub(super)` from `step_compilers` is visible in the `adapters` module tree).

**Tests**
- name: all eight `compile_rejects_*` tests from Task 1.2
  - command: `cargo test -p camel-core --lib compile_rejects`
  - assert: all eight pass now (call sites wired).
- name: full core suites
  - command: `cargo test -p camel-core --lib` and
    `cargo test -p camel-core --test runtime_commands_test`
  - assert: all green, including the five canonical live tests from Task 1.2.

**Acceptance**
- The eight core compile-level red tests and the five canonical live tests (incl. both
  C7 sentinels reading the persisted aggregate) pass.
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `cargo clippy -p camel-core -- -D warnings` exits 0; `cargo fmt --check` exits 0.
- `git diff` shows ONLY guard-call insertions plus the import; no classifier or
  message-shape changes.

- [x] 1.4

## Task 1.5 — DSL error-handler document guard

**Files**
- `crates/camel-dsl/src/compile.rs` (modified — `validate_error_handler` extended)

**Steps**
1. In `validate_error_handler`, after the existing `retry` check: if
   `eh.dead_letter_channel` is `Some(uri)`, run the existing DSL wrapper
   `guard_static_destination("dead_letter_channel", uri)?;` (raw rendering — this is
   the blessed 705 surface; the wrapper already calls
   `camel_core::destination_template` after Task 1.1).
2. Inside the existing `on_exceptions` clause loop, after the
   `OnExceptionStepsHandledByConflict` check: if `clause.handled_by` is `Some(uri)`,
   run `guard_static_destination("handled_by", uri)?;`
3. `from:` gets NO guard anywhere (C3/mission ruling).

**Tests**
- name: `error_handler_document_rejects_templated_dead_letter_channel`,
  `error_handler_document_accepts_clean_dead_letter_channel`,
  `error_handler_document_rejects_templated_handled_by`,
  `error_handler_document_accepts_clean_handled_by` (from Task 1.2)
  - command: `cargo test -p camel-dsl error_handler_document`
  - assert: all four pass.
- name: full DSL suite
  - command: `cargo test -p camel-dsl`
  - assert: green — zero regressions in the 705 tests (raw message rendering
    unchanged there).

**Acceptance**
- `cargo test -p camel-dsl` exits 0.
- `git diff` shows only the two guard insertions in `validate_error_handler`.
- `cargo clippy -p camel-dsl -- -D warnings` exits 0; `cargo fmt --check` exits 0.

- [x] 1.5

## Task 1.6 — C3 audit: no hot-reload/watch path journals or loud-logs the DSL load error

**Files**
- `/home/shared/tmp/destination-guard-backstop/red-evidence.log`
  (modified — append a `## C3 AUDIT` section; untracked)
- possibly a new bd issue (only if a violation is found)

**Steps**
1. Enumerate every path that loads route documents outside the interactive CLI
   surface and could journal or log a DSL load error:
   `grep -rn "parse_yaml\|parse_routes_with_env\|compile_route\|materialize_and_compile\|discover_routes"
   crates/camel-core/src crates/camel-cli/src crates/camel-config/src
   crates/camel-bundles/src --include="*.rs" | grep -v test` and read each hit's error
   path. Specifically inspect:
   - `crates/camel-core/src/hot_reload/` (module + watch loop + adapters, including
     `crates/camel-core/src/hot_reload/adapters/reload_watcher.rs` — note it already
     logs `tracing::warn!("hot-reload: route discovery failed: ...")`; audit what `e`
     can carry),
   - template materialization reload (`crates/camel-dsl/src/template/materializer.rs`
     callers in camel-core hot reload),
   - `crates/camel-core/src/lifecycle/application/commands.rs` reload paths (they take
     route ids, not documents — confirm no document load there),
   - `crates/camel-cli` dev-watch / job reload paths,
   - `crates/camel-config/src` and `crates/camel-bundles/src` boot paths (config boot
     errors are caller-facing; confirm none journal into a `RouteFailed` event).
2. For each hit, record in the audit section: file:line, whether the DSL load error
   text can reach (a) a `RuntimeEvent`/journal persist, (b) a `tracing` call at
   `info`/`warn`/`error` level. The rule (C3): no journaling, no logging above
   `debug`.
3. If ANY violation is found: create
   `(cd /home/kenny/dev/rust-camel && bd create "dsl load error journaled/loud-logged on <path>" -t bug -p 2 --deps discovered-from:rc-811ii --json)`
   and record the bd id in the audit section. Non-blocking either way; no code change
   in this task.

**Tests**
- This is an audit task; the deliverable is the `## C3 AUDIT` section content plus,
  if a violation was found, the bd id. Command:
  `grep -c "C3 AUDIT" /home/shared/tmp/destination-guard-backstop/red-evidence.log` exits 0 with count >= 1.

**Acceptance**
- `## C3 AUDIT` section exists, names every inspected path with file:line and a
  journal/log verdict per path.
- Either `no violation` recorded, or a bd id recorded.

- [x] 1.6

## Task 1.7 — C6 + hygiene: dev-only file dep, lint gates, fmt/clippy

**Files**
- `crates/camel-builder/Cargo.toml` (verified, not edited unless C6 fails)
- possibly `red-evidence.log` (append `## C6` section)

**Steps**
1. `grep -n "camel-component-file" crates/camel-builder/Cargo.toml` — assert the ONLY
   occurrence is inside the `[dev-dependencies]` section. Append the proof to
   `red-evidence.log` under `## C6`.
2. `cargo xtask lint-component-deps` — must exit 0 (C6).
3. `cargo xtask lint-single-source` — must exit 0 (C5).
4. `cargo xtask lint-unwrap`, `cargo xtask lint-glob-imports`,
   `cargo xtask lint-secrets` — must exit 0 (touched-code hygiene).
5. `cargo fmt --check --all` — must exit 0.
6. `cargo clippy -p camel-core -p camel-dsl -p camel-builder --all-targets -- -D
   warnings` — must exit 0.

**Tests**
- command: the six commands above, each recording its exit code in
  `red-evidence.log` under `## C6 / HYGIENE`.

**Acceptance**
- All six exit 0; the `## C6` section proves dev-only placement.

- [x] 1.7

## Task 1.8 — Full gate run (C5) and green sweep

**Files**
- `red-evidence.log` (append `## GATE TABLE` section; outside the worktree)

**Steps**
1. Run and record exit codes, in this order (each command prefixed
   `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/destination-guard-backstop/target`):
   - `cargo test -p camel-dsl`
   - `cargo test -p camel-core --lib`
   - `cargo test -p camel-core --lib --features test-support`
   - `cargo test -p camel-builder`
   - `cargo test -p camel-component-file`
   - `cargo test -p camel-core --test runtime_commands_test`
   - `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   - `cargo test --workspace --lib`
   - `cargo clippy -p camel-core -p camel-dsl -p camel-builder --all-targets -- -D warnings`
   - `cargo xtask lint-component-deps`
   - `cargo xtask lint-single-source`
2. Run the full local sweep as a transient unit with `--wait` (it BLOCKS until the
   unit finishes and propagates its exit code — `--collect` without `--wait`
   garbage-collects the unit before the exit status can be read; the
   e_opus 709/713 ruling notes `--wait` is the tested form), and read the exit code
   IN THIS TURN:
   `systemd-run --user --wait --unit=fleet-gates-destination-guard-backstop bash -c
   'cd /home/shared/rust-camel-worktrees/destination-guard-backstop &&
   TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/destination-guard-backstop/target
   SCCACHE_CACHE_SIZE=12G bash scripts/gates-local.sh'`
   — the command returns the sweep's exit status directly; record it. Requires exit 0;
   `GATES_SKIP`/network gates stay CI-owned per the registry. If the unit fails
   oddly, recover the status with
   `systemctl --user show -p ExecMainStatus --value fleet-gates-destination-guard-backstop`
   then `systemctl --user reset-failed fleet-gates-destination-guard-backstop`.
3. `openspec validate destination-guard-backstop --type change --json` — must pass.
4. Append the `## GATE TABLE` section to `red-evidence.log`: one line per gate with
   name + exit code + N/A notes (none expected: Rust is touched).
5. Verify all Task 1.2 red surfaces are now GREEN: re-run the four red commands from
   Task 1.2 step 3 and append a `## GREEN SUMMARY` with one `GREEN <test name>` line
   per rejection surface (21 rejection tests) plus `PIN` confirmations for the 12
   accept/pin tests.
6. Do NOT merge, do NOT archive, do NOT close bd. Park follows.

**Tests**
- Every command above; the gate table is the test record.

**Acceptance**
- Every recorded exit code is 0 (or an explicitly justified N/A — none expected).
- The sweep unit ran with `--wait`, its exit status read in-turn.
- `## GREEN SUMMARY` covers all 21 rejection surfaces and the 12 accept/pin tests.

- [x] 1.8
