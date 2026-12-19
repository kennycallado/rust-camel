# Tasks: on-exceptions-uri-vocabulary

Single-phase change (design.md has no `## Phases` section): documentation
of the `InvalidUri`/`EndpointUri` classification asymmetry, a permanent
runtime-path test in `camel-component-redis`, and the docs note. No
vocabulary, matcher, or behaviour changes anywhere.

## camel-component-redis

### Task 1.1: Permanent test pinning the producer-side XREADGROUP InvalidUri runtime raise

**Files:**
- `crates/components/camel-redis/src/producer_command_rejection_tests.rs` (new)
- `crates/components/camel-redis/src/lib.rs` (modified — one `#[cfg(test)] mod` line)

**Steps:**
1. In `crates/components/camel-redis/src/lib.rs`, register the test module
   next to the existing `mod blocking_pop_tests;` line (~:286):
   `#[cfg(test)] mod producer_command_rejection_tests;`
2. Create `crates/components/camel-redis/src/producer_command_rejection_tests.rs`
   with a module doc comment: "Pins the runtime raise path behind the
   matchable `InvalidUri` on_exceptions kind (bd rc-j73x9, blessed delta
   specs/dsl/spec.md): a producer-side `command=XREADGROUP` endpoint parses
   and creates its producer at startup, and the rejection
   ('XREADGROUP is a consumer-only command') fires per exchange, after
   connection checkout, propagating unchanged to the route error handler."
3. Write the test `producer_xreadgroup_rejection_raises_invalid_uri_at_runtime`
   (full shape in Tests below). Drive the producer through the existing
   harness helper `crate::stream_fake_tests::call_producer(&server,
   command, extra, exchange) -> Result<Exchange, CamelError>`
   (`stream_fake_tests.rs:713-723`) — it encapsulates
   `producer_config` + `RedisProducer::new` + `producer.call`. Import
   `camel_component_api::CamelError`,
   `camel_component_api::{Exchange, Message}`, and, from
   `crate::stream_fake_tests`, `StreamFakeServer` (the helper is
   `pub(crate)`, same as in `blocking_pop_tests.rs`).
4. Run the test command from Acceptance; verify it passes.
5. Run `cargo fmt --check -p camel-component-redis` and
   `cargo clippy -p camel-component-redis --all-targets -- -D warnings`;
   fix anything they flag.

**Tests:**
- `producer_xreadgroup_rejection_raises_invalid_uri_at_runtime`:
  - setup: start
    `StreamFakeServer::start(Vec::new()).await.expect("fake server must
    bind")` (empty scripted plan — handshake `CLIENT/SELECT/AUTH/HELLO` is
    answered built-in by `serve_connection`; the XREADGROUP arm raises
    client-side before any application command reaches the wire).
  - action: `call_producer(&server, "XREADGROUP",
    "&key=s1&group=g&consumer=c&count=10&block=100",
    Exchange::new(Message::default())).await` — note the LEADING `&` in
    `extra` (`producer_config` formats
    `?command={command}{extra}` with no separator,
    `stream_fake_tests.rs:705-710`; command matching is exact-string,
    `config.rs:339`).
  - assert: the outcome is `Err(CamelError::InvalidUri(msg))` and
    `msg` contains `"XREADGROUP"` (exact variant match, not string-class
    sniffing of another variant).
  - command: `cargo test -p camel-component-redis --lib
    producer_xreadgroup_rejection_raises_invalid_uri_at_runtime`
  - expected: passes after this task (it is a new pin on existing
    behaviour; if it FAILS, stop and report — that would contradict the
    blessed design probe and must be escalated, not worked around).

**Acceptance:**
- `cargo test -p camel-component-redis --lib
  producer_xreadgroup_rejection_raises_invalid_uri_at_runtime` exits 0.
- `cargo test -p camel-component-redis` exits 0 — the full component lane
  per AGENTS.md `## COMPONENT LANES` (the focused `--lib` filter does not
  replace the lane; `--lib` never compiles `tests/`).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-redis --all-targets -- -D warnings`
  exits 0.
- No `unwrap()` outside tests; no production code paths modified (the
  lib.rs diff is the one `mod` line only).

- [x] 1.1

## camel-dsl

### Task 1.2: Document the InvalidUri/EndpointUri asymmetry in the vocabulary and guard comments

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified — comments only)

**Steps:**
1. Extend the `supported_exception_kinds` doc comment (the
   `/// Kind vocabulary accepted by error_handler.on_exceptions clauses.`
   block starting ~:1343): after the existing intentionally-unmatchable
   paragraph, add a paragraph (keep line width ≤ 80) stating: `InvalidUri`
   is deliberately NOT in the startup-unmatchable set — besides the
   startup-window URI/parameter parse sites (camel-endpoint `uri.rs`
   `parse_uri` internals, generated param parsers in
   `camel-endpoint-macros`, component `from_uri`/config parse,
   `create_consumer` fail-fasts), it has a runtime raise path: the Redis
   component rejects a producer-side `command=XREADGROUP` endpoint with
   `CamelError::InvalidUri` on the first exchange, after connection
   checkout, and it propagates unchanged to the route error handler
   (`camel-component-redis/src/executor.rs:362`, retry passthrough
   `executor.rs:996-998`, producer propagation `producer.rs:317-318`;
   pinned by the `camel-component-redis`
   `producer_xreadgroup_rejection_raises_invalid_uri_at_runtime` test).
   Note the public `Processor` contract
   (`camel-api/src/processor.rs`) permits any producer to surface
   `CamelError` variants per exchange, so Redis is the audited built-in
   example, not an exclusive source. `EndpointUri` stays unmatchable
   because its raises are construction/merge-time only (YAML parse
   duplicate-key, canonical-URI merge at route assembly).
2. Extend the `STARTUP_UNMATCHABLE_VARIANTS` const doc comment (:3544-3546,
   the block beginning
   `/// Variants raised only at startup fail-fast: they abort route`,
   const declared at :3547):
   add one sentence — `InvalidUri` is deliberately absent from this set
   (runtime producer-side raise path; see the vocabulary doc comment
   above), so classifying it here would break the disjoint-union guard.
3. Touch NOTHING else in the file: no vocabulary entries, no matcher
   arms, no pins, no test code. Verify with
   `git diff --stat` that only comment lines changed.
4. Run `cargo test -p camel-dsl` (the classification guard and all
   pins are untouched and must stay green).

**Tests:**
- No new tests (documentation-only task). Existing tests are the guard:
  - `test_exception_kind_vocabulary_classification_guard`: unchanged and
    green — `InvalidUri` stays in the vocabulary, disjoint union holds.
  - `test_compile_error_handler_kind_list_guard`: unchanged and green.
  - command: `cargo test -p camel-dsl` (runs both guards plus the rest of
    the crate suite; Cargo accepts only ONE positional test filter, so a
    two-name filter list is invalid).
  - expected: pass (these pins were green before and must stay green).
- Scenario-ownership note for the blessed delta's new scenario
  ("InvalidUri kind matches a producer-side command rejection"): Task 1.1
  owns the RAISE half (producer-side `InvalidUri` at exchange time); the
  CLAUSE-MATCH half is owned by the pre-existing DSL pins — the
  `exception_kind_matches("InvalidUri", InvalidUri(..))` structural pin
  (compile.rs:5009-5012) and the kind-list/`sample_error_for_kind`
  coverage (:3467, :4159) — which this task keeps green.
- The eight RETAINED scenario headers in the blessed delta are covered by
  these existing tests (verified names, no new DSL tests needed):
  - "UnsupportedMediaType is matchable" and "NotAcceptable is matchable" →
    `test_compile_error_handler_unsupported_media_type_matches`
    (compile.rs:4378) and
    `test_compile_error_handler_not_acceptable_matches` (:4420) — each
    pins the positive match against its media-kind error and the negative
    match against an unrelated `Io` error.
  - "ProcessorErrorWithSource is matchable and distinct from the
    ProcessorError alias" → the ProcessorErrorWithSource alias-distinction
    assertions in the compile_error_handler matcher tests (negative
    `kind: ProcessorError` against `ProcessorErrorWithSource`).
  - "EndpointCreationFailed kind matches both endpoint-creation variants"
    and "no distinct EndpointCreationFailedWithSource kind value" →
    `endpoint_creation_failed_with_source_kind_value_rejected` plus the
    family-matching assertions (both variants match the
    `EndpointCreationFailed` kind value).
  - "intentionally unmatchable kinds stay rejected" →
    `test_compile_error_handler_startup_and_deferred_kinds_still_rejected`
    (ConfigValidation, EndpointUri, HostCapability, TemplateReload loop).
  - "vocabulary-variant guard test pins the classification inventory" and
    "inventory guard classifies the grouped endpoint-creation variant" →
    `test_exception_kind_vocabulary_classification_guard` (disjoint
    union + grouped-target liveness).

**Acceptance:**
- `cargo test -p camel-dsl` exits 0 (the order's gate: full crate suite,
  not `--lib`).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `git diff` shows comment-only changes in `compile.rs` (no code lines
  added or removed).

- [x] 1.2

## docs

### Task 1.3: Document unmatchable startup kinds and the InvalidUri exception in the error-handling guide

**Files:**
- `docs/src/concepts/error-handling.md` (modified)

**Steps:**
1. Read the file to find the section discussing `error_handler` clauses
   (`handled_by` is discussed around :220, the catch-all clause section
   `### Catch-all clause (kind: "*")` runs :250 through ~:308). Insert a
   new `###`-level section named
   `Unmatchable startup error kinds` between the end of that section and
   the next heading `### Global error handler` (:311) — do not split the
   catch-all section's yaml examples.
2. Write the section (English, factual, ≤ 15 lines, no emoji): startup
   fail-fast errors abort route compilation/creation and never reach the
   route error handler, so their `CamelError` variants are rejected as
   unknown `on_exceptions` kinds — `EndpointUri` (endpoint-URI
   construction/merge at YAML parse and route assembly) and
   `ConfigValidation` are the built-in examples; `TemplateReload` is
   deferred pending a lifecycle-path decision. `InvalidUri` is the
   deliberate exception that stays matchable: besides URI/parameter
   parsing at endpoint build (startup), the Redis component raises it at
   exchange-processing time when a producer-side endpoint uses the
   consumer-only `command=XREADGROUP` — the clause can catch that
   rejection at runtime.
3. Run `cd docs && mdbook build` to confirm the guide builds.

**Tests:**
- No Rust tests (docs-only task).
- command: `cd docs && mdbook build`
- expected: build exits 0 with no warnings about the edited file.

**Acceptance:**
- `cd docs && mdbook build` exits 0.
- The section uses only existing domain terms (`on_exceptions`,
  `CamelError` variant names) — no invented vocabulary.
- `cargo xtask lint-context-citations` exits 0 (docs lint).

- [x] 1.3
