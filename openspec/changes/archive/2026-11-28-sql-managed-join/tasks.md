# Tasks: sql-managed-join

Single-phase change: one ordered task list, executed top to bottom. Task 1.1
reproduces the hole on unmodified behavior (TDD red/green baseline); tasks
2.1–5.1 build the contract bottom-up; 6.1 migrates the PG suite; 7.1 finishes
docs and the schema gate.

KNOWN RED WINDOW: between Task 3.1 and Task 6.1 the camel-dsl join-keyed
fixtures and the PG rollback suite are intentionally red (implicit-join
fixtures stop joining until 4.1/6.1 migrate their URIs). The conductor must
NOT run workspace-wide gates mid-sequence — only each task's own Acceptance
commands.

## camel-component-sql (reproduce first)

### Task 1.1: Reproduce the Managed auto-commit hole (passes on current code)

**Files:**
- `crates/components/camel-sql/src/producer.rs` (modified — `#[cfg(test)]` module only)

**Steps:**
1. In the existing `#[cfg(test)]` module of `producer.rs`, add a test that builds a `SqlProducer` programmatically via `SqlEndpoint::new*` with `SqlEndpointConfig { transaction_mode: TransactionMode::Managed, ..from_uri defaults }` (no `JoinScope` installed), runs one `process` against the unit-tier in-memory fixture already used by neighboring producer tests, and returns `Ok`.
2. Assert the exchange completes successfully (proof: today the Managed config silently takes the Auto pool path and auto-commits). Do NOT assert on logs yet — Task 5.1 owns the log assertion.

**Tests:**
- `managed_outside_a_block_auto_commits_today`: setup — programmatic endpoint, `transaction_mode = Managed`, no `JoinScope::current()`; action — `producer.call(exchange)`; assert — `Ok`, and the fixture row exists (statement executed on the pool path); command — `cargo test -p camel-component-sql --lib managed_outside_a_block_auto_commits_today`; expected — **passes on current code** (this IS the reproduction; it flips to a typed-error assertion in Task 5.1).

**Acceptance:**
- `cargo test -p camel-component-sql --lib` exits 0.
- `cargo fmt --check --all` and `cargo clippy -p camel-component-sql --all-targets -- -D warnings` exit 0.

- [x] 1.1

## camel-api

### Task 2.1: Two new TransactionError variants

**Files:**
- `crates/camel-api/src/transaction.rs` (modified)

**Steps:**
1. Add variant `ManagedOutsideBlock { uri: String }` with `#[error("transactionMode=Managed on endpoint '{uri}' requires an enclosing transacted {{ datasource }} block; wrap the step in a transacted block or use transactionMode=Auto")]`. Document that `uri` MUST be pre-redacted by the constructor (`camel_api::redact::redact_url`).
2. Add variant `ManagedUnsupportedOnConsumer { uri: String }` with `#[error("transactionMode=Managed is not supported on a sql consumer endpoint '{uri}': a transacted block wraps pipeline steps, not route sources; use transactionMode=Auto")]`. Same pre-redaction rule.
3. Match style of neighboring variants (thiserror, field docs).

**Tests:**
- `managed_outside_block_message_points_at_the_block`: setup — `TransactionError::ManagedOutsideBlock { uri: "sql:select 1?[redacted]".into() }`; action — `format!("{e}")`; assert — message contains "requires an enclosing transacted", "transactionMode=Auto", and the uri; command — `cargo test -p camel-api managed_outside_block_message_points_at_the_block`; expected — fails before the variant exists, passes after.

**Acceptance:**
- `cargo test -p camel-api --lib` exits 0; `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.

- [x] 2.1

## camel-core (predicate + walk + bake gate + registration seam)

### Task 3.1: One join predicate, the route-level ManagedOutsideBlock scan, Managed-keyed bake gate

**Files:**
- `crates/camel-core/src/transacted_walk.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` (modified)
- `crates/camel-core/src/lifecycle/application/commands.rs` (modified)
- `crates/camel-core/src/lifecycle/application/commands_tests.rs` (modified)
- `crates/camel-core/src/context_tests.rs` (modified)

**Steps:**
1. In `transacted_walk.rs`, add `pub fn joins_block(uri: &str, datasource: &str) -> bool` built on the existing `sql_uri_facts` parser (`:463-522`, covering both parse branches): scheme `sql:` (case-insensitive), `datasource` param equals `datasource`, `transactionMode` param equals the exact case-sensitive token `Managed`. Also export `pub fn is_managed_sql_uri(uri: &str) -> bool` (the Managed leg alone) for the outside-block scan and Task 4.1. Return `false` on unparseable URIs.
2. Rewrite the local `is_joined_sql_uri` (`transacted_walk.rs:558`) to delegate to `joins_block`; rewrite `joined_sql_uri` (`join_scope_baked.rs:112`) to delegate to `joins_block`; update the module comment at `join_scope_baked.rs:33` (membership now requires `transactionMode=Managed`). Both new `pub fn`s get `///` docs (lint-missing-docs-ratchet); fix the `transacted_walk.rs` module doc (`:40`) and the `check_per_arm` doc (`:394-397`) to state the new gating.
3. Add the route-level scan `pub fn walk_managed_steps_outside_blocks(steps: &[BuilderStep]) -> Result<(), CamelError>`: document order, RECURSE into child steps via the same `child_steps` mechanism `walk_outermost_blocks` uses (`transacted_walk.rs:189-204`), reuse `static_step_uri` (`:530`), skip ONLY `BuilderStep::Transacted` subtrees, and on a `sql:` URI whose `transactionMode` is `Managed` return `CamelError::Transaction(TransactionError::ManagedOutsideBlock { uri: camel_api::redact::redact_url(uri) })`. Also cover the circuit-breaker fallback the same way `walk_route_definition_transacted_blocks` covers it. NOTE: a lowered `RouteDefinition` carries NO walkable onException steps — `ExceptionPolicy` holds a compiled handler, not steps (`route_definition.rs:762-794`) — so the seam scan covers `definition.steps()` + `circuit_breaker_fallback` only; onException clause steps are covered DSL-side in Task 4.1 where `DeclarativeRoute` still carries them. Extend `walk_route_definition_transacted_blocks` (its body at `transacted_walk.rs:170-181`; `commands.rs:288` is the call site) to call the new scan after the existing block walk; keep the existing error precedence — block offences first, then the out-of-block scan.
4. Export the scan for the DSL entries (Task 4.1 calls it; nothing to do in camel-dsl here).
5. Rewrite the `joined_sql_uri_matches_scheme_and_datasource` unit tests (`join_scope_baked.rs:533-548`) to the new membership: `sql:...?datasource=pg&transactionMode=Managed` matches; the same URI without `transactionMode=Managed` does NOT; `transactionMode=managed` (wrong case) does NOT; foreign datasource and non-sql URIs do NOT.
6. Gate `check_per_arm`'s sql guards on the predicate: `RuntimeSqlInJoinedStep` and `TransactionControlSql` (`transacted_walk.rs:398-435`) currently fire for ANY in-block sql step; thread the block datasource into `check_per_arm` and guard both checks with `joins_block(uri, datasource)` so an in-block `Auto` step (not joined) is exempt and a `Managed` in-block step keeps the guards.
7. Migrate the camel-core fixtures gated on the tightened predicate (URIs gain `&transactionMode=Managed`, names kept; where a test asserts the exact offender `step:` string, update it to track the edited URI):
   - structural walk fixtures: `walk_reports_structural_before_per_arm` (`:1283`), `walk_rejects_parallel_split_over_joined_sql` (`:1538`), `walk_rejects_multicast_and_wiretap_over_joined_sql` (`:1561`), `walk_rejects_async_and_seda_handoffs_over_joined_sql` (`:1593`);
   - per-arm (now predicate-gated by step 6): `walk_rejects_transaction_control_sql` (~`:1056`), `walk_rejects_transaction_control_sql_nested` (`:1067`), `walk_rejects_end_and_abort_dialect_aliases` (`:1104`), `walk_rejects_comment_obfuscated_control_sql` (`:1126`), `walk_rejects_control_sql_with_comment_glued_to_keyword` (`:1153`), the rejection leg of `walk_rejects_prepare_transaction_but_allows_plain_prepare` (`:1173`), `walk_rejects_prepare_transaction_despite_whitespace_and_comments` (`:1210`), `walk_rejects_per_arm_before_manager_resolution` (`:1506`, stays a precedence proof — per-arm now beats manager for a JOINED step), `deferred_walk_per_arm_precedes_manager_resolution` (`:1674`, COMMIT + percent-encoded `file%3A` legs; its clean/ManagerMissing leg stays green); the runtime-sql-source siblings `walk_rejects_percent_encoded_file_source` (`:1252`), `walk_rejects_runtime_sql_in_joined_step` (`:1309`), `walk_rejects_runtime_sql_in_joined_step_nested` (`:1338`) — the non-block standalone legs stay Auto (outside a block, runtime SQL is normal); and in `context_tests.rs`: `route_definition_block_rejects_parallel_split` (`:743`, offender URI at `:765`).
   - positive (acceptance-path) fixtures flip to Managed so the joined guard's false-positive coverage survives: `walk_accepts_sql_mentioning_control_words_mid_statement` (`:1083`), `walk_allows_plain_prepare_with_transaction_prefixed_name` (`:1234`), `walk_accepts_benign_comment_prefix_on_select` (`:1270`), the plain-`PREPARE` allowance leg of `:1174`;
   - canonical/registration-seam fixtures in `commands_tests.rs`: `canonical_fan_in_rejects_transaction_control_sql` (`:1144`), `canonical_block_rejects_parallel_split` (`:1617`), `canonical_block_rejects_wiretap_and_multicast` (`:1657`, WireTap + Multicast legs; the foreign-datasource leg stays green — unconditional rule);
   - bake-gate fixtures: `joined_sql_step_bakes_scope_at_producer` (`:403`), `joined_sql_step_behind_buffer_layer_still_baked` (`:436`), `intercepted_skip_to_joined_sql_is_wrapped` (`:497`).

Fixture hints for this task: give each migrated fixture a DISTINCT statement text (`redact_url` drops the query string, so identical statements make offender assertions ambiguous); block tests need the fake manager + a `postgres://` URL like their neighbors; the outside-block test asserts the db_url credential is ABSENT from the rendered error.

**Tests:**
- `managed_outside_a_block_fails_at_load_with_a_named_error` (prescribed name): setup — a lowered `RouteDefinition` with NO transacted block containing a `to` step with uri `sql:select 1?db_url=postgres://u:p@h/db&transactionMode=Managed`; action — call `walk_route_definition_transacted_blocks` (registration seam entry, `commands.rs:288`) via the existing test harness in `commands_tests.rs`; assert — the typed variant is `ManagedOutsideBlock`, the rendered error contains the REDACTED uri (`db_url` masked), and contains "requires an enclosing transacted"; command — `cargo test -p camel-core --lib managed_outside_a_block_fails_at_load_with_a_named_error`; expected — fails before this task's code, passes after.
- `auto_step_outside_a_block_still_loads`: setup — same route with `transactionMode=Auto` (or no transactionMode); action — same walk; assert — `Ok(())`; command — `cargo test -p camel-core --lib auto_step_outside_a_block_still_loads`; expected — passes before and after (regression guard).
- `managed_inside_a_block_loads`: setup — a `Transacted` block wrapping a `Managed` sql step on the block datasource (fake manager resolver as in neighboring tests); action — `walk_transacted_block`; assert — `Ok(())`; command — `cargo test -p camel-core --lib managed_inside_a_block_loads`; expected — **passes before and after** (regression guard: the old predicate is mode-agnostic and already returns Ok; this pins that the tightened predicate still admits Managed in-block).
- `managed_step_inside_block_is_skipped_by_the_outside_scan`: setup — route with a block containing a Managed step plus a Managed step OUTSIDE the block; action — route-level walk; assert — `ManagedOutsideBlock` names the OUTSIDE step's uri; command — `cargo test -p camel-core --lib managed_step_inside_block_is_skipped_by_the_outside_scan`; expected — fails before, passes after.
- `auto_step_in_block_control_sql_allowed`: setup — a `Transacted` block containing an `Auto` sql step whose statement text contains `COMMIT`; action — `walk_transacted_block`; assert — `Ok(())` (per-arm guards are predicate-gated: no `TransactionControlSql` for a non-joined step); command — `cargo test -p camel-core --lib auto_step_in_block_control_sql_allowed`; expected — fails before this task (ungated guard fires `TransactionControlSql` today), passes after step 6.

**Acceptance:**
- `cargo test -p camel-core --lib` exits 0; `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0; `cargo xtask lint-missing-docs-ratchet` exits 0.
- `grep -c "transactionMode" crates/camel-core/src/transacted_walk.rs` ≥ 2 (predicate lives there, not duplicated).

- [x] 3.1

## camel-dsl (first-stage delegate + route entries + consumer from-URI + fixtures)

### Task 4.1: Route-level scan on both compile entries, Managed consumer from-URI rejection, fixture migration

**Files:**
- `crates/camel-dsl/src/transacted_validation.rs` (modified)
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/tests/transacted_load_rejections.rs` (modified)
- `crates/camel-dsl/tests/transacted_load_wiring_test.rs` (modified — only if it asserts unqualified Auto joins)

**Steps:**
1. In `transacted_validation.rs`, rewrite `is_joined_sql_uri` (`:301`) and its step-facts twin to delegate to `camel_core::transacted_walk::joins_block`; keep the local `sql_uri_facts`/`sql_step_facts` parsers for the OTHER checks (foreign/unnamed datasource), which stay unconditional for any in-block sql step. Migrate the first-stage validation fixtures gated on the predicate (URIs gain `&transactionMode=Managed`, names kept, offender strings tracked): `validation_rejects_parallel_split_over_joined_sql` (`:557`), `validation_rejects_multicast_over_joined_sql` (`:598`), `validation_rejects_wire_tap_over_joined_sql` (`:617`), `validation_rejects_async_producer_handoff` (`:638`), `validation_rejects_seda_handoff` (`:654`), `validation_walks_blocks_nested_in_other_eips` (`:801`), and flip the positive twin `validation_accepts_sequential_split_over_joined_sql` (`:579`) to Managed so the acceptance path keeps proving the joined guard admits benign SQL.
2. Extend the first-stage declarative check (`validate_transacted_blocks`, called at `compile_declarative_route_with_resolver`, `compile.rs:291`) to ALSO scan route body steps outside blocks — plus the route's `onException` clause steps, fallback, and `from` URI — for `transactionMode=Managed` sql steps and `Managed` `from` URIs: body/from with `Managed` → `CamelError::Transaction(TransactionError::ManagedOutsideBlock { redacted })`; `from` with `Managed` → `TransactionError::ManagedUnsupportedOnConsumer { redacted }`. Reuse `is_managed_sql_uri` from camel-core (Task 3.1); recurse via the EXISTING `child_steps`/`walk_steps` machinery (`transacted_validation.rs:349-399`), skipping `DeclarativeStep::Transacted`; cover the route body, `on_exceptions[].steps`, the circuit-breaker fallback, and `from`.
3. Hook the canonical route lowering entry: at the END of `compile_canonical_steps_at` (`compile.rs:736-746`), for `block_depth == 0` only, run the same outside-block scan over the canonical step list so a blockless canonical route with a Managed step fails identically.
4. In `compile.rs` tests (~`:8110-8125`), extend the source-level assertions so the "all entries share one structural walk" wiring proof also asserts the new scan call on all three entries — declarative assertions read `include_str!("transacted_validation.rs")`, canonical assertions read `compile.rs` production text, the seam assertion reads `include_str!("../../camel-core/src/transacted_walk.rs")`.
5. Fixture migration in `transacted_load_rejections.rs` — join-keyed rejections now need a Managed step to trigger; add `&transactionMode=Managed` to the sql URIs in: `parallel_split_inside_block_rejected`, `multicast_inside_block_rejected`, `wiretap_inside_block_rejected`, `async_handoff_inside_block_rejected`, `seda_escape_inside_block_rejected`, `enrich_sql_step_inside_block_rejected`, `poll_enrich_sql_step_inside_block_rejected`, `walk_rejects_transaction_control_sql_nested`, `walk_rejects_runtime_sql_in_joined_step_nested`, `walk_per_arm_rejection_not_masked_by_manager_missing` (`:467` — uses an unqualified Auto COMMIT uri; with per-arm predicate-gated it would pass the walk and fail with `ManagerMissing` instead of `TransactionControlSql`), and `canonical_fan_in_rejects_transaction_control_sql_at_parse` (`:750`). Names unchanged. Structural fixtures (`stream_list`, `foreign_datasource`, `unnamed_datasource`/`unnamed_bare_sql_step`, `nested_transacted_block`, `dynamic target` fixtures, `unregistered_datasource_fails_at_load`, `on_exception_clause`, `circuit_breaker_fallback`, `foreign_wiretap_uri`) stay unchanged.
6. Add the five new dsl-level tests below (the two listed in the Tests block plus the two canonical/on-exception mirrors and the consumer-from test): `canonical_fan_in_rejects_managed_outside_block_at_parse` — same route as the declarative Managed-outside test through the canonical/unresolved parse seam, expecting `ManagedOutsideBlock` with `uri == "sql:select 1?[redacted]"`; and `dsl_rejects_managed_in_on_exception_clause` — a `Managed` sql step inside the route's `onException` clause, expecting the same typed error (mirrors `on_exception_clause_transacted_rejected` `:271`).

**Tests:**
- `dsl_rejects_managed_outside_a_block_at_load` (prescribed name): setup — declarative YAML route `from("direct:x").to("sql:select 1?db_url=postgres://u:p@h/db&transactionMode=Managed")`, no block; action — compile through the declarative entry (same helper as `compile_error` in this file); assert — typed `ManagedOutsideBlock`, message contains the redacted uri and "requires an enclosing transacted"; command — `cargo test -p camel-dsl --test transacted_load_rejections dsl_rejects_managed_outside_a_block_at_load`; expected — fails before Task 4.1's scan hook, passes after.
- `dsl_rejects_managed_consumer_from_uri_at_load`: setup — YAML route whose `from` is `sql:...?transactionMode=Managed`; action — declarative compile; assert — typed `ManagedUnsupportedOnConsumer` AND the message names the transacted-block rule; command — `cargo test -p camel-dsl --test transacted_load_rejections dsl_rejects_managed_consumer_from_uri_at_load`; expected — fails before, passes after.
- `dsl_allows_managed_inside_a_block_at_load`: setup — YAML route with a `transacted { datasource }` block containing the Managed sql step (unregistered manager is fine at this stage — assert the OUTSIDE scan is not what fires); action — declarative compile; assert — failure is `ManagerMissing` (proves the Managed step passed the outside scan and the block walk ran); command — `cargo test -p camel-dsl --test transacted_load_rejections dsl_allows_managed_inside_a_block_at_load`; expected — **passes before and after** (the declarative compile already fires `ManagerMissing` for this route today; the guard proves the outside scan does not intercept in-block Managed steps).

**Acceptance:**
- `cargo test -p camel-dsl` exits 0 (full crate).
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- Every rewritten fixture keeps its original test fn name: `git diff -- crates/camel-dsl | grep -E '^-\s*(async )?fn '` prints nothing; exactly FIVE new `fn` names added.

- [x] 4.1

## camel-component-sql (producer branch, consumer backstop, removals)

### Task 5.1: Managed joins or fails typed; Auto always pool path; reject-by-config deleted

**Files:**
- `crates/components/camel-sql/src/producer.rs` (modified)
- `crates/components/camel-sql/src/consumer.rs` (modified)
- `crates/components/camel-sql/src/config.rs` (modified)
- `crates/components/camel-sql/src/lib.rs` (modified)
- `crates/components/camel-sql/src/endpoint.rs` (modified)

**Steps:**
1. `producer.rs` process branch (`:211-219`): check `config.transaction_mode` FIRST. `Auto` → existing pool path unconditionally (even when `JoinScope::current()` is `Some`). `Managed` + `Some(scope)` → `run_joined_statement` (unchanged). `Managed` + `None` → `Err(CamelError::Transaction(TransactionError::ManagedOutsideBlock { uri: redact_url(self.endpoint_uri) }))` — the endpoint's stored URI (step 3 plumbing), never rebuilt from `db_url`. Rewrite the `:211-215` comment (no longer "regardless of mode"; mode gates the join).
2. Delete the `:295-301` warn block ("transactionManager not yet implemented").
3. Plumb the endpoint URI: add `endpoint_uri: Option<String>` (plus a setter) to the producer and consumer; `endpoint.rs:63-88` constructors pass `self.uri.clone()`; keep the public `new` signatures unchanged. `consumer.rs`: delete the `:607-613` warn block; add an early start check right AFTER the double-start guard (`consumer.rs:520-525`) and BEFORE pool init — `transaction_mode == Managed` → `Err(CamelError::Transaction(TransactionError::ManagedUnsupportedOnConsumer { uri: redact_url(endpoint_uri) }))`.
4. `config.rs`: delete `validate_transaction_mode` (`:732-757`); delete the `lib.rs:99` call in `create_endpoint`; rewrite the `TransactionMode` enum docs (`:70-90`) — `Auto`: each statement auto-commits, autonomous everywhere, never joins a block; `Managed`: joins the enclosing transacted block's transaction, fails at load outside one; delete the `TODO(SQL-002)` comment. Update the `#[uri_param(... transactionMode ...)]` desc (`:565`) to `"Auto: auto-commit each statement. Managed: join the enclosing transacted block's transaction (fails at load outside a block)"`.
5. `endpoint.rs:20-23`: rewrite the comment — programmatic `Managed` construction is now legal and fails typed at producer process / consumer start; the load walk catches the URI surface.
6. `config.rs` tests: DELETE `managed_stays_rejected_at_load` (replaced by the two tests below); KEEP `transaction_mode_defaults_to_auto`, `transaction_mode_managed_from_uri`, `transaction_mode_invalid_rejected` unchanged.
7. Flip Task 1.1's reproduction: annotate the test with `#[tracing_test::traced_test]` above `#[tokio::test]` (the macro injects `logs_contain` per test fn — there is nothing to hoist). Rename to `managed_producer_outside_a_block_fails_typed`; assert the `ManagedOutsideBlock` typed error AND `!logs_contain("transactionManager not yet implemented")`.
8. Add `managed_start_emits_no_fallback_warning` (prescribed name): setup — `#[tracing_test::traced_test]` capture; a `Managed`-configured producer and consumer outside any block; action — producer `call` + consumer `start`; assert — both return the typed errors, `!logs_contain("transactionManager not yet implemented")`, and (pool proof) `pool.get().is_none()` on both surfaces — neither surface initialized a pool; command — `cargo test -p camel-component-sql --lib managed_start_emits_no_fallback_warning`; expected — fails before, passes after.
9. `lib.rs:223`'s existing endpoint-creation test is rewritten IN PLACE as `managed_endpoint_creation_accepts_managed` (it already has the `NoOpComponentContext` harness): `create_endpoint("sql:select 1?db_url=postgres://localhost/test&transactionMode=Managed", ctx)` → `Ok`. Delete the `lib.rs:257` test with a one-line recorded reason (it asserts the removed rejection).
10. The ONE unit fixture installing `JoinScope` with a default `Auto` config is `joined_step_producer` (`producer.rs:2384`): set `transaction_mode: TransactionMode::Managed` on its config with a one-line comment (join-path intent). Its callers (`:2414`, `:2435`, `:2440`, `:2484`) inherit the fix.

**Tests:** (all in `cargo test -p camel-component-sql --lib`)
- `managed_producer_outside_a_block_fails_typed`: see step 7.
- `managed_start_emits_no_fallback_warning`: see step 8.
- `managed_endpoint_creation_accepts_managed`: see step 9.
- `joined_producer_uses_block_session`: existing join-path unit fixture (Managed config now) still passes — `cargo test -p camel-component-sql --lib joined` (adjust name pattern to the real fixture names found in the file).

**Acceptance:**
- `grep -rn "not yet implemented" crates/components/camel-sql/src/` returns zero hits.
- `grep -n "validate_transaction_mode" crates/components/camel-sql/src/` returns zero hits.
- `cargo test -p camel-component-sql --lib` exits 0.
- `cargo clippy -p camel-component-sql --all-targets -- -D warnings` exits 0; `cargo fmt --check --all` exits 0.

- [x] 5.1

## camel-test (PG suite migration + prescribed fixtures) and workspace sweeps

### Task 6.1: Migrate joining PG fixtures to transactionMode=Managed; add the three prescribed PG tests

**Files:**
- `crates/camel-test/tests/sql_transacted_test.rs` (modified)

**Prereq (run by the conductor before dispatching):** PostgreSQL up — `docker run -d --name sql-managed-join-pg --network host -e POSTGRES_PASSWORD=postgres postgres:16-alpine` (reuse an existing healthy container if present); `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres`.

**Steps:**
1. Every route fixture that relies on joining gains `&transactionMode=Managed` on its `sql:` URIs — `route_transacted_block_commits`, `route_transacted_block_rolls_back_all_steps`, `route_transacted_block_commit_uncertain_is_fatal`, `route_transacted_block_bakes_join_scope` (in-block steps only; the direct-callee step stays `Auto`), `route_transacted_block_joined_batch_atomic`, `route_transacted_block_borrows_producer_session`, `pg_p1`–`pg_p6`, the `joined_producer`/`joined_call` helpers, and `pg_lend_dropped_mid_statement_marks_rollback_only` (`:1993`, its sql URIs at `:2008`/`:2015`). Names unchanged.
2. `sql_deadline_ordering.rs` (unit-tier fake session): fixtures drive the session seam directly — keep as-is (no route compile, no join surface).
3. Verify-only sweeps (no edit expected): `camel-builder/tests/canonical_spec_test.rs::builder_canonical_supports_transacted_block` (authoring shape), `camel-integration-test/src/tier.rs::tier_transacted_block_recurses_into_body` (composition), `camel-bundles/src/lib.rs` manager registration tests (unaffected) — run their suites, record results in the task report.
4. Add the three prescribed tests (pattern sources: `route_transacted_block_borrows_producer_session` `:2574` without the observer; twins modeled on `route_transacted_block_commits` `:1058` / `route_transacted_block_rolls_back_all_steps` `:2092`; fixture style `boot_transacted_harness_with`, DDL helpers `run_ddl`/`scalar_i64`/`table_count`):
   - `managed_inside_transacted_block_joins_the_transaction`: two-step outbox route (UPDATE + INSERT, both `transactionMode=Managed`) in a `transacted` block; clean twin persists both rows; failing twin (second statement violates PK) leaves NEITHER row. Assert both twins.
   - `auto_inside_a_block_stays_autonomous`: block on a `max_connections≥2` datasource; three inserts in order — an `Auto` sql INSERT (must succeed), a `Managed` sql INSERT (succeeds), then a `Managed` sql INSERT that violates the PK; assert the failing Managed row is absent AND the earlier Auto row is present AND the first Managed row is absent (joined rows rolled back, the Auto row persisted).
   - `managed_producer_uses_the_joined_handle`: `max_connections=1` datasource, block with a `Managed` INSERT then a `Managed` SELECT; assert the SELECT observes the uncommitted row and the route completes without deadlock (join proof on one connection).

**Step 0 (before editing):** run the UN-migrated suite once against PG and record the red test list — `SQLTRANS_PG_URL=... cargo test -p camel-test --features integration-tests --test sql_transacted_test` — this is the deliberate-rewrite evidence for the park.

**Tests:**
- `managed_inside_transacted_block_joins_the_transaction`: setup — PG via `SQLTRANS_PG_URL`, harness boot; action — run clean + failing route twins; assert — clean: both rows `table_count`/`scalar_i64` visible; failing: zero rows; command — `SQLTRANS_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres cargo test -p camel-test --features integration-tests --test sql_transacted_test managed_inside_transacted_block_joins_the_transaction`; expected — passes on first run after migration + new code (the pre-migration red is captured in step 0).
- `auto_inside_a_block_stays_autonomous`: as above, command `... --test sql_transacted_test auto_inside_a_block_stays_autonomous`; expected — fails before (today Auto joins), passes after.
- `managed_producer_uses_the_joined_handle`: as above, command `... --test sql_transacted_test managed_producer_uses_the_joined_handle`; expected — fails before, passes after.
- Regression: the FULL migrated suite `SQLTRANS_PG_URL=... cargo test -p camel-test --features integration-tests --test sql_transacted_test` exits 0 (all 21 tests green with Managed URIs); `cargo test -p camel-test --features integration-tests --no-run` compiles the whole integration surface.
- Lint hygiene: `// allow-test-wait: <reason>` on any `ctx.lock().await` barrier (pattern sites `:1517`, `:1103`); route drives run under `tokio::time::timeout`; no sleeps.

**Acceptance:**
- Full `sql_transacted_test` suite exits 0 against PG.
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` exits 0.
- Full-crate lanes: `cargo test -p camel-builder`, `cargo test -p camel-integration-test`, `cargo test -p camel-bundles --features security` each exit 0 (sweep recorded).
- No renamed test fns: `git diff -- crates/camel-test/tests/sql_transacted_test.rs | grep -E '^-\s*(async )?fn '` prints nothing.

- [x] 6.1

## docs + schema

### Task 7.1: Docs stop saying "not implemented"; schema description updated

**Files:**
- `docs/src/sql-transactions.md` (modified)
- `docs/src/components/database.md` (modified)
- `crates/components/camel-sql/src/config.rs` (modified — `#[uri_param]` desc only, if Task 5.1 deferred it)

**Steps:**
1. `docs/src/sql-transactions.md`: rewrite the `:82` roadmap sentence — the endpoint-creation rejection is GONE; Managed outside a block is a route-level typed load error. Rewrite the `:92-93` runtime bullet ("Every SQL step on the block datasource joins one transaction") to the join-keyed contract. Rewrite the `:128` bullet to the landed contract: `transactionMode=Managed` becomes join-required (typed load error outside a block); **`Auto` inside a block stays autonomous — it never joins; a block whose sql steps are all `Auto` commits nothing as one unit (each statement auto-commits on its own connection)**. Retitle the "Lands in slice 3" section to past tense describing what landed.
2. `docs/src/components/database.md:44`: replace the "REJECTS `transactionMode=Managed` at load ... until `rc-qv2iz` lands" paragraph — multi-statement atomicity is now: wrap the sql steps in a `transacted { datasource }` block with `transactionMode=Managed`; a single multi-statement `sql:` call with `Auto` remains valid and unchanged. Keep the existing rollback/discard explanation for the Auto path.
3. ADR/doc drift: `docs/adr/0101-*` `:68-71` and `:219-222` state implicit join / "Auto inside a block joins" (the ADR self-amendment clause at `:7-8` authorizes amending in place); `CONTEXT-MAP.md` `:249` and `:127` carry the same implicit-join statement — rewrite all four to the join-keyed contract (Managed joins; Auto autonomous). Also update the `camel-builder/src/lib.rs:862-872` doc example (its transacted-block sql-step URIs gain `transactionMode=Managed`, otherwise the example silently stops joining).
4. The `#[uri_param]` desc for `transactionMode` (Task 5.1 step 4) has NO generated schema artifact downstream (expert-verified), so `cargo xtask schema --check` is run as the mission gate and expected green, not as a diff driver.

**Tests:**
- `schema gate`: command — `cargo xtask schema --check`; expected — exits 0.
- `mdbook tests`: command — `cd docs && mdbook test`; expected — exits 0 (no doc tests reference the removed rejection).
- `full local registry`: covered by the conductor's STAGE 4 `bash scripts/gates-local.sh` transient-unit sweep (this task must leave no known-red gate state behind).

**Acceptance:**
- `grep -rn "not implemented\|not yet implemented" docs/src/sql-transactions.md docs/src/components/database.md docs/src/adr/0101-*.md CONTEXT-MAP.md crates/components/camel-sql/src/config.rs` returns zero hits (record any legitimate unrelated match in the task report).
- `cargo xtask schema --check` exits 0; `cd docs && mdbook test` exits 0; `cargo test -p camel-builder --doc` exits 0.

- [x] 7.1
