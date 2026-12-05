# Tasks: idempotent-namespace

<!--
Single-phase change (design.md has no `## Phases` section). Ordered task
groups; each leaves its own crate's gates green. Intermediate cross-crate
breakage is explicit and prescribed, not accidental:
- Task 1.1 changes `IdempotentConsumerSegment::new` to `Result` → camel-core
  does not compile until Task 2.1 lands.
- Task 2.1 adds the `BuilderStep::IdempotentConsumer` field → camel-dsl does
  not compile until Task 3.1 lands (exhaustive literal at compile.rs:1992).
- Task 3.1 changes the DSL types → `cargo xtask schema --check` is red until
  Task 4.1 regenerates the schema/TS/lint copies (design.md §Schemas).
Per-task gates scope to the touched crate. Design is fixed by the e_opus
ruling (inbox/reference/e-opus-idempotent-namespace-2026-12-05.md).
-->

## camel-processor

### Task 1.1: namespace validator, segment field, compose point, constructor backstop

**Files:**
- `crates/camel-processor/src/idempotent_consumer.rs` (modified)
- `crates/camel-processor/src/idempotent_consumer_tests.rs` (modified)
- `crates/camel-processor/src/lib.rs` (modified)

**Steps:**
1. In `idempotent_consumer.rs`, add a public single-source validator next to
   `OnMissingKey`, with a `///` doc comment (missing-docs ratchet:
   `cargo xtask lint-missing-docs-ratchet` enforces it):
   `pub fn validate_idempotent_namespace(namespace: &str) -> Result<(), CamelError>`.
   Reject when: `namespace.is_empty()`, `namespace.len() > 64`, or any char is
   outside `[A-Za-z0-9._-]` (char scan, no regex crate). Error variant
   `CamelError::Config` with message
   `format!("idempotent_consumer: invalid namespace '{namespace}'; must match ^[A-Za-z0-9._-]{{1,64}}$")`
   — the message names the field `namespace`. Never trim or rewrite.
2. Add field `namespace: Option<String>` to `IdempotentConsumerSegment`
   (documented: composed-key source, validated at construction; fixed string,
   never an expression). Add it to the `Clone` impl.
3. Change `IdempotentConsumerSegment::new` to take
   `namespace: Option<String>` as the seventh parameter (between
   `on_missing_key` and `rt`) and return `Result<Self, CamelError>`. When
   `Some(ns)`, call `validate_idempotent_namespace(ns)?` — this is the
   fail-closed backstop; the doc comment must state that DSL route compile
   validates first and this constructor re-checks (e_opus ruling item 1/2).
   Update the struct doc's numbered step list: insert "compose
   `{namespace}:{key}` after the missing-key decision" between steps 1 and 2.
4. In `run`, immediately after the message-id `match` (which resolves
   absent/empty keys via `on_missing_key`) and before the pending-rollback
   recovery block, add exactly one compose point:
   ```rust
   // Namespace composition (blessed spec: eip-idempotency, "Namespace
   // partitions a shared idempotent repository"): every repository
   // operation and the pending/in_flight sets below use this composed key.
   let key = match &self.namespace {
       Some(ns) => format!("{ns}:{key}"),
       None => key,
   };
   ```
   No other line of `run` changes: `pending`/`in_flight`, the recovery
   `remove`, `contains`, eager/lazy `add`, failed-rollback `remove`,
   `clear_in_flight`, and log fields all read the same `key` binding. The
   `OnMissingKey::Process` early return stays before this point (key-less
   exchanges never compose).
5. Update the in-crate test constructor callers for the `Result` + new
   parameter: `build_segment` and `build_segment_with_rt` pass `None` and end
   with `.expect("built-in segments use a valid namespace")`; the six direct
   `IdempotentConsumerSegment::new` call sites (test file lines ~653, 753,
   791, 836, 873, 920) pass `None` in the new slot and `.expect(...)` the
   result.
6. Extend `MockRepo` for key capture without changing existing behaviour:
   add `keyed_ops: Mutex<Vec<(&'static str, String)>>` (tokio Mutex like
   `ops`), an `async fn record_keyed_op(&self, op: &'static str, key: &str)`
   helper (async: the tokio Mutex guard) and
   `async fn keyed_ops(&self) -> Vec<(String, String)>` accessor (owned
   Strings). Call it from `contains`, `add`, and `remove` alongside the
   existing `record_op`. Existing `ops` semantics stay untouched. Also add a
   `fail_remove_once: bool` field (default `false`) consulted ONLY when
   armed, plus a `remove_seen` atomic counter: a new constructor
   `failing_remove_once()` sets `fail_remove_once: true`, and `remove` fails
   with the synthetic error only while `fail_remove_once` is armed and
   `remove_seen` was 0 (then succeeds). `MockRepo::new()` and
   `failing_remove()` behave exactly as today (blessed scenario 2 requires
   the recovery remove to succeed, while the existing
   `eager_rollback_then_retry_runs_child_again` test at
   `idempotent_consumer_tests.rs:1530` needs the default mock untouched).
7. In `crates/camel-processor/src/lib.rs` (~line 91), extend the crate-root
   re-export to
   `pub use idempotent_consumer::{IdempotentConsumerSegment, MessageIdSource, OnMissingKey, validate_idempotent_namespace};`
   — Task 3.1 calls it as `camel_processor::validate_idempotent_namespace`.

**Tests:** (executable spec — name, arrange, act, assert)
- `namespace_separates_two_routes_on_a_shared_repository`: one
  `Arc<MockRepo>`; segment A via `IdempotentConsumerSegment::new(repo.clone(),
  header_message_id(), child_a, false, false, OnMissingKey::Fail,
  Some("a".into()), rt).expect(...)` (child_a counts into counter_a), segment
  B same with `Some("b")` and counter_b, sharing the repo. Act: run
  `exchange_with_id("k")` through each segment (fresh exchange per run).
  Assert: both outcomes are `Completed`; `counter_a.count() == 1` and
  `counter_b.count() == 1` (both children ran); `repo.contains_key("a:k")` and
  `repo.contains_key("b:k")` are true; `repo.contains_key("k")` is false;
  `repo.keyed_ops()` contains `("contains","a:k")`, `("add","a:k")`,
  `("contains","b:k")`, `("add","b:k")`. Command:
  `cargo test -p camel-processor namespace_separates_two_routes_on_a_shared_repository`.
  Expected: fails to compile before Step 3/4 (no namespace param), red after
  Step 3 alone, green when done.
- `namespace_key_reaches_pending_and_in_flight`: segment with
  `Some("a")`, `eager=true`, `remove_on_failure=true`, over
  `MockRepo::failing_remove_once()`. Act: first delivery of key `k` with a
  `Failed` scripted child → rollback `remove` fails → key queued. Assert:
  outcome `Failed`; `pending_keys(&segment.rollback_state)` contains exactly
  `"a:k"` (not `"k"`); `in_flight_keys(&segment.rollback_state)` is empty
  after the failed delivery (helpers at
  `idempotent_consumer_tests.rs:1189-1205` take `&SharedRollbackState`).
  Second delivery of the same key through `segment.clone()`: recovery remove
  SUCCEEDS this time (blessed scenario 2: "WHEN the recovery remove
  succeeds"). Assert: `repo.keyed_ops()` shows the recovery attempt as
  `("remove","a:k")` and there is no `("remove","k")` entry;
  `pending_keys(&segment.rollback_state)` is empty after the recovery.
  Command:
  `cargo test -p camel-processor namespace_key_reaches_pending_and_in_flight`.
- `absent_namespace_keeps_the_key_unchanged`: `build_segment(repo, Completed,
  false, false)` (namespace `None`). Act: run `exchange_with_id("k")`.
  Assert: outcome `Completed`; `repo.contains_key("k")`; `repo.keyed_ops()`
  contains `("add","k")` and no entry whose key is `"a:k"`. Command:
  `cargo test -p camel-processor absent_namespace_keeps_the_key_unchanged`.
- `empty_key_is_still_missing_before_prefixing`: segment with `Some("a")`,
  default `OnMissingKey::Fail`. Act: run an exchange whose `messageId` header
  is `Value::String("".into())` (the sync arm filters it to `None`).
  Assert: outcome `Failed` with a message containing `idempotent_consumer`;
  `repo.keyed_ops()` is empty (no `contains`/`add` ever ran; nothing composed
  and nothing stored). Command:
  `cargo test -p camel-processor empty_key_is_still_missing_before_prefixing`.
- `namespace_validator_rejects_invalid_values`: table-driven over
  `("", " ", "a:b", "a".repeat(65), "a/b")` → each
  `validate_idempotent_namespace(case)` is `Err` and the message contains
  `namespace`. Command:
  `cargo test -p camel-processor namespace_validator_rejects_invalid_values`.
- `namespace_validator_accepts_boundary_values`: table-driven over
  `("a", "a".repeat(64), "a.b-c_d", "A9._-", "0-._")` → each is `Ok(())`.
  Command:
  `cargo test -p camel-processor namespace_validator_accepts_boundary_values`.
- `constructor_backstop_rejects_invalid_namespace`: `new(..., Some("a:b".into()), rt)`
  returns `Err` whose message contains `namespace`; same for
  `Some("".into())` and `Some(" ".into())`. Command:
  `cargo test -p camel-processor constructor_backstop_rejects_invalid_namespace`.

**Acceptance:**
- `cargo test -p camel-processor` exits 0 (all pre-existing tests still pass).
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo xtask lint-unwrap` exits 0 (only `expect` with reasons in tests).
- The compose point is the single `match &self.namespace` in `run`; no
  repository call or set operation references a pre-composition key (verified
  by reviewer reading the diff).

- [x] 1.1

## camel-core

### Task 2.1: BuilderStep field, step-compiler pass-through, test-site updates

**Files:**
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/core.rs` (modified)
- `crates/camel-core/src/startup_validation.rs` (modified — test constructor at line 618)
- `crates/camel-core/src/idempotent/redb_repository.rs` (modified — test helper at line 544)
- `crates/camel-core/tests/expression_failure_propagation_test.rs` (modified — constructor at line 387)

**Steps:**
1. Add `namespace: Option<String>` as the last field of the
   `BuilderStep::IdempotentConsumer` variant in `route_definition.rs`
   (doc comment: "Optional namespace prefix composed as `{namespace}:{key}`
   before every repository operation and pending-rollback use; validated at
   DSL compile and re-checked by the segment constructor (bd rc-xmqo2)").
2. In `step_compilers/core.rs`, destructure `namespace` in the
   `BuilderStep::IdempotentConsumer` arm and pass it to
   `IdempotentConsumerSegment::new(...)` in the new seventh slot; propagate
   the constructor `Result` with `?` so an invalid programmatic namespace
   fails route build (backstop surface).
3. Update the Debug-format test in `route_definition.rs` (~line 1819-1832):
   the constructor gains `namespace: None` and the expected string gains
   `, namespace: None` before the closing brace (field order = declaration
   order).
4. Update the remaining construction sites mechanically with `namespace: None`
   (or `None` in the constructor slot): the in-file compiler test literal at
   `step_compilers/core.rs:1038`, `startup_validation.rs:618`,
   `redb_repository.rs:544` (plus `.expect("valid namespace")` on the
   constructor call), `tests/expression_failure_propagation_test.rs:387`.
   Sites using `BuilderStep::IdempotentConsumer { steps, .. }` patterns
   (`startup_validation.rs:157`, `transacted_walk.rs:889`) need no change.

**Tests:** (executable spec — name, arrange, act, assert)
- Existing `golden_debug_output_all_variants` Debug test
  (`route_definition.rs:1336`, assertion updated at ~1832): arrange the same
  `BuilderStep::IdempotentConsumer` with `namespace: None` → act:
  `format!("{step:?}")` → assert the exact string including
  `, namespace: None }`. Command: `cargo test -p camel-core --lib`. Expected:
  red before Step 1 (field missing), green after.
- `compiled_namespace_reaches_the_segment_keys` (middle-hop coverage — the
  compiler call site is where the feature could be silently disabled):
  extend the existing compiler test module in `step_compilers/core.rs`
  (~line 1037, which already registers the "memory" idempotent repository).
  Arrange: a `BuilderStep::IdempotentConsumer` with
  `namespace: Some("a".into())` over a shared `Arc<dyn IdempotentRepository>`
  handle the test keeps; compile it through the step compiler. Act: run one
  keyed exchange (key `k`) through the compiled segment to completion.
  Assert: the repository handle ends with the key `a:k` and never sees `k`.
  Control: the same literal with `namespace: None` stores plain `k`.
  Command: `cargo test -p camel-core --lib
  compiled_namespace_reaches_the_segment_keys`.
- `expression_failure_propagation_test` must keep passing with the updated
  constructor site. Command:
  `cargo test -p camel-core --test expression_failure_propagation_test`.

**Acceptance:**
- `cargo test -p camel-core --lib` exits 0 (includes
  `compiled_namespace_reaches_the_segment_keys`).
- `cargo test -p camel-core --test expression_failure_propagation_test` exits 0.
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
  exits 0 (camel-core lane per AGENTS.md COMPONENT LANES).
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `grep -rn "IdempotentConsumerSegment::new" crates/camel-core/src` shows the
  production call passing `namespace` with `?`.

- [x] 2.1

## camel-dsl

### Task 3.1: DSL field on both defs, yaml pass-through, compile-time validation

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified)
- `crates/camel-dsl/src/model.rs` (modified)
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/src/compile.rs` (modified)

**Steps:**
1. `route_ast.rs` — add to `IdempotentConsumerBody` (after `on_missing_key`):
   ```rust
   /// Optional namespace prefix: when set, the step composes
   /// `{namespace}:{key}` for every repository operation and its
   /// pending-rollback state, so two steps with different namespaces never
   /// treat each other's keys as duplicates on a shared repository. Must
   /// match `^[A-Za-z0-9._-]{1,64}$`; invalid values fail route compile.
   #[serde(default)]
   pub namespace: Option<String>,
   ```
   The doc comment is the generated schema/TS description (do not shorten).
2. `model.rs` — add the same field (same doc intent) to
   `IdempotentConsumerStepDef` after `on_missing_key`.
3. `yaml.rs` — in the `RouteDslStep::IdempotentConsumer` conversion
   (~line 1904), carry `namespace: body.namespace` into the
   `IdempotentConsumerStepDef`. Do NOT validate here: the single validation
   site is compile (ruling: "validate at compile time"; `deny_unknown_fields`
   already rejects unknown siblings).
4. `compile.rs` — in `compile_idempotent_consumer_step` (~line 1977), after
   the `OnMissingKey::parse` line:
   ```rust
   if let Some(ns) = def.namespace.as_deref() {
       camel_processor::validate_idempotent_namespace(ns)?;
   }
   ```
   and pass `namespace: def.namespace` into the `BuilderStep::IdempotentConsumer`
   literal. The validator's error already names the field and the accepted
   shape; do not wrap or rewrite it.

**Tests:** (executable spec — name, arrange, act, assert)
- `invalid_namespace_fails_at_compile` (mission test 4): table-driven over
  `("", " ", "a:b", "a".repeat(65), "a/b")`; for each, build the same YAML
  route as `dsl_rejects_invalid_on_missing_key_value` but with
  `namespace: "{raw}"`. Parse with `crate::yaml::parse_yaml_to_declarative`
  (`yaml.rs:110` — MUST succeed: parse is not the gate), extract the
  `DeclarativeStep::IdempotentConsumer` def, then compile it via
  `compile_declarative_step` (`compile.rs:1349`) — that call MUST return
  `Err` whose message contains `namespace` (and for `a:b` also shows the
  offending value). Command:
  `cargo test -p camel-dsl invalid_namespace_fails_at_compile`. Expected: red
  before Step 4, green after.
- `namespace_compile_accepts_valid_values`: mirror
  `dsl_accepts_on_missing_key_fail_and_process` (`compile.rs:8090`) using the
  `idempotent_step` helper (`compile.rs:8074`) extended to also return the
  `namespace` field; positive boundary table
  `("billing", "a".repeat(64), "a.b-c_d", "A9._-")` → compile succeeds and
  the compiled `BuilderStep::IdempotentConsumer` carries
  `namespace: Some(value)`. Command:
  `cargo test -p camel-dsl namespace_compile_accepts_valid_values`.
- `idempotent_consumer_parses_namespace`: extend the existing
  `idempotent_consumer` YAML parse test family in `yaml.rs`: a route with
  `namespace: "billing"` parses to `def.namespace == Some("billing")`; the
  existing default-parse test gains `assert_eq!(def.namespace, None, ...)`.
  Command: `cargo test -p camel-dsl idempotent_consumer_parses`. Expected:
  green after Steps 1-3.
- Existing on_missing_key and deny_unknown_fields tests keep passing
  (`deny_unknown_fields` must still reject unknown siblings — namespace is
  additive). Command: `cargo test -p camel-dsl`.

**Acceptance:**
- `cargo test -p camel-dsl` exits 0.
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- Validation exists at exactly one DSL site (`compile.rs`), calling the
  single `camel_processor::validate_idempotent_namespace` — no regex crate
  dependency added, no duplicate rule.

- [x] 3.1

## schemas, xtask guard, docs

### Task 4.1: regenerate schema/TS/lint copy, guard test 6, user docs, CONTEXT-MAP term

**Files:**
- `schemas/dsl/route-schema.json` (generated — regenerate, never hand-edit)
- `schemas/ts/IdempotentConsumerBody.ts` (generated)
- `crates/camel-lint/schema/route-schema.json` (generated)
- `scripts/xtask/tests/idempotent_namespace_schema.rs` (new)
- `docs/src/eip/idempotent-consumer.md` (modified)
- `docs/src/yaml-dsl/step-verbs/resilience.md` (modified)
- `crates/camel-processor/CONTEXT.md` (modified)
- `CONTEXT-MAP.md` (modified)

**Steps:**
1. Regenerate with the mission target dir:
   `CARGO_TARGET_DIR=/home/shared/tmp/idempotent-namespace/target cargo xtask schema`
   from the worktree root. `git diff --stat` must show additive-only changes
   to the three generated files (`namespace` entries); hand-edits are
   forbidden and a reviewer must reject any non-generated drift.
2. New xtask guard test `scripts/xtask/tests/idempotent_namespace_schema.rs`
   following the `generated_ts_imports_resolve.rs` file-access style (fs
   reads from the workspace root via `CARGO_MANIFEST_DIR`; `unwrap_or_else`
   panics with the path). Primary test carries the prescribed mission name:
   - test `schema_and_ts_carry_the_namespace_field`: read
     `schemas/ts/IdempotentConsumerBody.ts` and assert it contains a
     `namespace` field declaration (`namespace: string | null`); read
     `schemas/dsl/route-schema.json` and
     `crates/camel-lint/schema/route-schema.json`, parse each with
     `serde_json`, and assert `$defs.IdempotentConsumerBody.properties.namespace`
     exists with the schemars string/null representation (assert the property
     key exists; do not over-pin the representation).
   - test `generated_copies_stay_in_sync`: assert the two JSON Schema copies
     are byte-identical to each other (the xtask regenerator writes both).
3. Docs — `docs/src/eip/idempotent-consumer.md`: add a `namespace` section
   stating the composed-key contract (blessed spec sentence), the validation
   rule `^[A-Za-z0-9._-]{1,64}$` enforced at route compile, and BOTH
   documented limitations: (a) an un-namespaced key `a:x` equals key `x`
   under namespace `a` — documented, not detected; (b) `namespace` is
   unrelated to `idempotent_repo.key_prefix`, and adding `namespace` to an
   existing step leaves its old un-prefixed keys unmatched (they become
   invisible to the step, not deleted).
4. Docs — `docs/src/yaml-dsl/step-verbs/resilience.md`: add a `namespace` row
   to the `idempotent_consumer` field table (type optional string, default
   absent, compile-time rule, one-line contract).
5. Docs — `crates/camel-processor/CONTEXT.md`: next to the existing
   `on_missing_key` coverage (~lines 74, 105, 240-244), document
   `validate_idempotent_namespace` (single source, also the constructor
   backstop), the segment `namespace` field, and the compose point location
   (after the missing-key decision, before pending-rollback recovery).
   Update the "Public API surface" row (~line 105) to list
   `validate_idempotent_namespace`. Use directory/file locators that satisfy
   `cargo xtask lint-context-citations` (no bare `file.rs:NNN`-only
   references) where the new prose cites code.
6. `CONTEXT-MAP.md` — add ONE Key Terms entry in the cross-crate terms block
   (~line 131 area): `namespace — idempotent consumer` stating the
   composed-key contract sentence and the limitation, citing ADR-0099 inline
   and bd `rc-xmqo2`. Do NOT extend the ADR-0099 index line (line 125) —
   ADR-0099 does not decide `namespace`. Disambiguate from Redis key
   namespacing (line 157) and "open namespace" (line 225) in one clause.

**Tests:** (executable spec — name, arrange, act, assert)
- `schema_and_ts_carry_the_namespace_field`: arrange: regenerated TS + JSON
  on disk → act: read files → assert the TS `namespace` declaration and the
  `$defs.IdempotentConsumerBody.properties.namespace` property in BOTH JSON
  copies. Command: `cargo test -p xtask --test idempotent_namespace_schema`.
  Expected: red before Step 1, green after.
- `generated_copies_stay_in_sync`: same command; asserts the two JSON Schema
  copies are byte-identical.

**Acceptance:**
- `cargo xtask schema --check` exits 0.
- `cargo test -p xtask --test idempotent_namespace_schema` exits 0.
- `cargo test -p xtask` exits 0 (no xtask regression).
- `cargo test -p camel-lint` exits 0 (lint copy refreshed — a stale copy
  would make `camel lint` reject `namespace:`).
- `cargo xtask lint-context-citations` exits 0 (docs edits).
- `cargo xtask lint-doc-links` exits 0 (docs edits).
- `git diff` on the three generated files shows only the `namespace`
  additions.

- [x] 4.1
