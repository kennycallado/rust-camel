# Tasks: transacted-load-gate

Single phase (design.md "## Phases": single coherent slice). Order is
load-bearing: Task 1.1 is the RED reproduction; 1.2–1.4 make it green;
1.5–1.7 prove the moved gate and update downstream consumers.

Worktree: `/home/shared/rust-camel-worktrees/transacted-load-gate`.
`export CARGO_TARGET_DIR=/home/shared/tmp/transacted-load-gate/target`.
Never build in main. Env notes: debuginfo-free profiles; do not set
RUSTFLAGS.

## camel-dsl + camel-core — the gate move

### Task 1.1: RED — rewrite the wiring test to the deferral contract (failing reproduction)

**Files:**
- `crates/camel-dsl/tests/transacted_load_wiring_test.rs` (modified — deliberate, visible rewrite)

**Steps:**
1. Replace the file doc-comment: the production loaders now DEFER the
   manager check to route build; this file pins deferral (YAML+JSON), the
   surviving structural rejections, and (added by Task 1.5) the route-build
   proofs.
2. Delete `yaml_production_loader_rejects_block` and
   `json_production_loader_rejects_block` and the
   `assert_manager_missing` helper.
3. Add `parse_defers_the_manager_check_when_no_registry_is_supplied`:
   arrange = the existing `TRANSACTED_YAML` and `TRANSACTED_JSON` fixtures
   (clean transacted block on datasource `pg`; the sql steps are Auto — no
   `transactionMode=Managed` token — but the BLOCK-level manager check
   fires on the block datasource either way); act =
   `parse_yaml_with_threshold_and_security(yaml, 1024, SecurityCompileContext::default())`
   and `parse_json_with_threshold_and_security(json, 1024, ..)`;
   assert = both return `Ok(routes)` with one route whose id is `tx-route`.
4. Add `parse_still_rejects_structurally_invalid_blocks`: three sub-cases in
   one test, each a YAML fixture through
   `parse_yaml_with_threshold_and_security`:
   (a) `parallel` split inside the block reaching a joined sql step →
   `Err(CamelError::Transaction(TransactionError::ParallelInBlock { .. }))`;
   (b) in-block Managed sql step with `COMMIT` in the statement text →
   `Err(.. TransactionError::TransactionControlSql { .. })`;
   (c) malformed block (`transacted:` with an unknown key `dataspell`) →
   parse error naming `dataspell` (variant not asserted — parser-level).
5. Run the test file. Expect: `parse_defers_the_manager_check_when_no_registry_is_supplied`
   FAILS with
   `Err(CamelError::Transaction(ManagerMissing { datasource: "pg" }))`
   (today's parse gate — the bug); `parse_still_rejects_structurally_invalid_blocks`
   passes.
6. Save the failing output to
   `/home/shared/tmp/transacted-load-gate/repro-red.txt` (the park cites it).

**Tests:**
- `parse_defers_the_manager_check_when_no_registry_is_supplied`: fixtures above → parse both → `Ok`, route id `tx-route`.
- `parse_still_rejects_structurally_invalid_blocks`: three fixtures → parse each → typed `ParallelInBlock`, typed `TransactionControlSql`, unknown-key error naming `dataspell`.

**Acceptance:**
- `cargo test -p camel-dsl --test transacted_load_wiring_test` shows exactly
  test 1 failing with `ManagerMissing { datasource: "pg" }` and test 2
  passing.
- `repro-red.txt` exists and contains the failure.
- `cargo fmt --check -p camel-dsl` exits 0.

- [x] 1.1

### Task 1.2: camel-core walk seam — `None` resolver means "no registry, defer"

**Files:**
- `crates/camel-core/src/transacted_walk.rs` (modified)

**Steps:**
1. Change `walk_transacted_block_deferred(step, resolve_manager:
   Option<&dyn Fn(&str) -> Option<Arc<dyn TransactionManager>>>)`. The
   mapping is entry-level; `WalkResolvers` and the `walk_block` tail are
   UNCHANGED: `None` → `walk_block(step, None)` (structural + per-arm only,
   defer — the manager tail never runs); `Some(f)` →
   `walk_block(step, Some(WalkResolvers { resolve_manager: f,
   resolve_url: None }))` (supplied-but-missing → `ManagerMissing`).
   Update the fn's doc-comment: production parse entries pass `None`
   (defer to route build); the per-arm precedence note stays.
2. `walk_transacted_block` (registry-backed, unchanged signature) is
   untouched. Registration seam and canonical arm callers are untouched.
3. Update the module doc-comment paragraphs that say "production:
   always-absent" (lines ~80-90, ~110-120): parse seams defer; route build
   owns the gate.
4. Update the two deferred-entry unit tests (see Tests). In
   `deferred_walk_per_arm_precedes_manager_resolution` the clean-block
   assertion becomes TWO assertions (None → Ok; Some(absent) →
   ManagerMissing) and the per-arm cases pass `Some(absent)`.
   `walk_ignores_non_transacted_input` passes `None`.

**Tests:**
- `walk_ignores_non_transacted_input`: `walk_transacted_block_deferred(&sql("sql:select 1?datasource=x"), None)` → `Ok(())`.
- `deferred_walk_per_arm_precedes_manager_resolution`: clean block → `None` gives `Ok`, `Some(&|_| None)` gives `TransactionError::ManagerMissing { datasource: "pg" }`; COMMIT-text block and percent-encoded `file%3A` block with `Some(absent)` → `TransactionControlSql` / `RuntimeSqlInJoinedStep` (per-arm before manager, unchanged).

**Acceptance:**
- `cargo test -p camel-core --lib transacted_walk` passes.
- `cargo clippy -p camel-core -- -D warnings` exits 0 (affected paths).
- `cargo fmt --check -p camel-core` exits 0.

- [x] 1.2

### Task 1.3: camel-dsl threading — production entries defer, test seam keeps a registry

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/tests/transacted_load_rejections.rs` (modified — deliberate flips, enumerated below)
- `crates/camel-dsl/tests/transacted_dark_test.rs` (modified — deliberate flip)

**Steps:**
1. Change the internal alias use to
   `type ResolveManager<'a> = Option<&'a dyn Fn(&str) -> Option<Arc<dyn camel_api::TransactionManager>>>`
   and thread it through all internal fns that currently take
   `ResolveManager<'_>` (compile_declarative_route_with_resolver,
   compile_declarative_route_body, compile_declarative_steps, the
   container/step helpers — ~10 sites, mechanical signature change).
   The `#[cfg(test)] compile_error_handler` unit test (compile.rs ~927)
   currently passes `&|_| None` — it must pass `None` after the change.
2. `compile_declarative_route_with_stream_cache_threshold` passes `None`.
   Update its doc-comment: the dark contract is resolved — production loads
   defer the manager gate to route build; structural + per-arm checks still
   run here.
3. `compile_declarative_route_with` wraps its `&dyn Fn` argument in `Some`
   (existing callers keep compiling; a supplied-but-empty resolver still
   fails `ManagerMissing` at that seam).
4. `compile_declarative_route` (the public no-resolver entry used by
   `transacted_load_rejections.rs`) defers like the choke point.
5. Verify the `DeclarativeStep::Transacted` arm's call text
   `walk_transacted_block_deferred(&built, resolve_manager)` compiles
   unchanged (the Option flows straight through). The
   `declarative_and_canonical_share_one_walk` source assertions must stay
   green unmodified.
6. Deliberate test flips in `transacted_load_rejections.rs` (all go through
   `compile_error` → `compile_declarative_route`, the production entry):
   - `on_exception_clause_transacted_rejected`: LEAVE for Task 1.4 (it
     changes expectation again there — do not touch in this task beyond
     noting it will fail).
   - `circuit_breaker_fallback_transacted_rejected` → rename
     `circuit_breaker_fallback_block_defers_manager_gate_to_route_build`,
     assert `compile_ok(yaml)` (add a small `compile_ok` helper next to
     `compile_error`), comment: the registration seam keeps the gate
     (commands.rs walk).
   - `unregistered_datasource_fails_at_load` → rename
     `unregistered_datasource_defers_to_route_build`, assert Ok, comment:
     route-build proofs live in transacted_load_wiring_test.rs (prescribed
     tests 3–4).
   - `walk_rejects_unregistered_datasource_nested` → rename
     `nested_block_defers_manager_gate`, assert Ok.
   - `dsl_allows_managed_inside_a_block_at_load` → keep name, assert Ok,
     comment: in-block Managed reaches route build ungated at parse.
   - Do NOT touch `walk_per_arm_rejection_not_masked_by_manager_missing`
     (stays green: per-arm fires with a `None` resolver too),
     `dsl_rejects_managed_in_on_exception_clause` (ManagedOutsideBlock
     scan is parse-level), or any structural test.
7. Deliberate flip in `transacted_dark_test.rs`:
   `transacted_block_fails_at_load_dark` → rename
   `transacted_block_defers_while_dark`; assert Ok; rewrite the file
   doc-comment (the dark contract is resolved: parse defers, route build
   gates). `authoring_equivalence_under_fake_manager` (test seam) is
   untouched.
8. Check compile.rs's own `#[cfg(test)]` unit tests for any that relied on
   the always-absent production resolver returning `ManagerMissing` through
   a public compile entry; adjust expectations the same way if found
   (report what was found either way).
9. Update the doc-comment stragglers that codify the always-absent
   contract (reviewer-verified locations): `crates/camel-dsl/src/compile.rs`
   ~3229 ("ManagerMissing fires at load today" inside
   `transaction_kind_is_supported_and_matches` — the test stays green, the
   comment goes stale), `crates/camel-dsl/src/model.rs` ~537,
   `crates/camel-dsl/src/transacted_validation.rs` ~32 and ~560, and the
   `crates/camel-dsl/tests/transacted_load_rejections.rs` file header
   (:1-13 — rewrite to the deferral contract). Comment/doc-only edits.
10. One-sentence docs truth: `docs/src/sql-transactions.md` (near the
    load-rejection list, ~82-84) — manager existence is decided at route
    build (the registry's phase); parse defers. If this file changes,
    `mdbook build docs` runs at the mission gates.

**Tests:**
- `parse_defers_the_manager_check_when_no_registry_is_supplied` (Task 1.1) now passes — the reproduction goes green.
- `circuit_breaker_fallback_block_defers_manager_gate_to_route_build`: fallback fixture → `compile_declarative_route` → `Ok`.
- `unregistered_datasource_defers_to_route_build`: clean block on `pg` → Ok.
- `nested_block_defers_manager_gate`: block nested in a loop → Ok.
- `dsl_allows_managed_inside_a_block_at_load`: in-block Managed joined step → Ok.
- `transacted_block_defers_while_dark`: production compile entry → Ok.
- `walk_per_arm_rejection_not_masked_by_manager_missing`: unchanged, still green (per-arm with `None`).

**Acceptance:**
- `cargo test -p camel-dsl` exits 0 EXCEPT
  `on_exception_clause_transacted_rejected` (expected to fail until Task
  1.4 — record it; if it passes, investigate before proceeding).
- `cargo test -p camel-core --lib` exits 0.
- `cargo fmt --check -p camel-dsl -p camel-core` and
  `cargo clippy -p camel-dsl -p camel-core -- -D warnings` exit 0.

- [x] 1.3

### Task 1.4: inline `on_exceptions` clause — explicit typed rejection, any depth

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/tests/transacted_load_rejections.rs` (modified)
- `crates/camel-dsl/tests/transacted_load_wiring_test.rs` (modified)

**Steps:**
1. In the inline `on_exceptions` clause lowering (compile.rs ~1002-1034,
   the block that filters `compiled_steps` down to `BuilderStep::Processor`),
   before the `filter_map`: scan `compiled_steps` for ANY
   `BuilderStep::Transacted` reachable at ANY depth — including inside
   container steps the clause would drop (`Filter`, `Split`, `Choice`,
   `Loop`, etc.). Add a private helper
   `fn lowered_steps_contain_transacted(steps: &[BuilderStep]) -> bool`
   recursing through container variants (match every container arm; return
   true at the first `Transacted`).
2. When found, return
   `Err(CamelError::RouteError("error_handler.on_exceptions: a transacted block is not supported inline — use handled_by instead".into()))`
   BEFORE the filter/warn logic (so the block can never be silently
   dropped). This runs AFTER clause-step compilation, so a per-arm rejection
   inside the block (e.g. `TransactionControlSql`) still wins first — the
   frozen precedence is preserved by construction.
3. Flip `on_exception_clause_transacted_rejected` in
   `transacted_load_rejections.rs`: rename to
   `on_exception_clause_transacted_rejected_typed_inline`; change the
   helper usage to capture `CamelError` (not just `TransactionError`) and
   assert the RouteError message contains
   "not supported inline" and "handled_by".
4. Add the prescribed test 6 to `transacted_load_wiring_test.rs` (see
   Tests): top-level clause case, nested-in-filter case, per-arm-first
   case.

**Tests:**
- `on_exception_clause_transacted_rejected_typed_inline`: clause YAML (existing fixture) → compile error is `CamelError::RouteError` containing "not supported inline" and "handled_by".
- `inline_on_exceptions_clause_rejects_a_transacted_block` (three sub-cases through `parse_yaml_with_threshold_and_security`):
  (a) clean block directly in clause steps → `Err(CamelError::RouteError(...))` naming the clause;
  (b) clean block nested inside a `filter` step in the clause → same typed rejection (any-depth coverage);
  (c) block with COMMIT-text Managed sql in the clause → `TransactionControlSql` fires, NOT the clause rejection (per-arm precedence).

**Acceptance:**
- `cargo test -p camel-dsl` exits 0 (all flips settled).
- `cargo clippy -p camel-dsl -- -D warnings` and
  `cargo fmt --check -p camel-dsl` exit 0.

- [x] 1.4

## Route-build proofs (real context) + loader-seam consumers

### Task 1.5: route-build gate proofs through a real CamelContext

**Files:**
- `crates/camel-dsl/tests/transacted_load_wiring_test.rs` (modified)

**Steps:**
1. Add test doubles local to the file (camel-core's test_support is
   pub(crate) — not reachable from an integration test):
   - `struct StubManager { datasource: &'static str }` implementing
     `camel_api::TransactionManager` (`datasource()` returns the name;
     `open_session()` returns a future resolving to
     `Err(CamelError::Transaction(TransactionError::JoinSessionMissing { datasource: .. }))`
     or an unimplemented-style typed error — never polled by these tests;
     `acquire_deadline()` returns `Duration::from_secs(1)`).
   - `struct PgUrlCatalog` implementing `camel_api::DatasourceCatalog`:
     `get_config("pg")` → `Some(DatasourceConfig { db_url:
     "postgres://localhost/pg", .. })` (read `camel_api::datasource::DatasourceConfig`
     fields first; it has no `Default` — fill required fields, only
     `db_url` is needed); `get_pool` → `Box::pin(async {
     Err(CamelError::RouteError("not used by load tests".into())) })`;
     `register_factory` → `Err(..)` (never called). Model: the `PgCatalog`
     fixture at `crates/camel-core/src/context_builder.rs` ~510-535.
   - `struct StubSqlComponent` implementing the `Component` trait with
     scheme `"sql"`: `create_endpoint` returns an endpoint whose producer
     is a no-op (never run — `direct:start` does not execute). Model: the
     spy component in
     `crates/camel-core/src/lifecycle/adapters/join_scope_baked.rs` tests
     ~245-320.
2. Context assembly for the ACCEPT-side tests (4 and 5): route build
   resolves step endpoints through the component registry, so a bare
   context fails `ComponentNotFound("sql")`. Register
   `camel_component_direct::DirectComponent` (already a camel-dsl
   dev-dependency — verify in Cargo.toml) and `StubSqlComponent` on the
   context BEFORE `add_route_definition` (`register_component` takes
   `&mut self` — bind the context as `let mut ctx`). The fail-closed test
   (3) needs no components: the registration walk fires before step
   resolution.
3. Add `route_build_accepts_a_registered_datasource` (prescribed test 4):
   `#[tokio::test]`; arrange = build the context per step 2
   (`CamelContext::builder().build().await` + components +
   `ctx.register_transaction_manager("pg", Arc::new(StubManager { datasource: "pg" }))`,
   `ctx.install_datasource_catalog(Arc::new(PgUrlCatalog))`); parse
   `TRANSACTED_YAML` through `parse_yaml_with_threshold_and_security`
   (production entry — defers); act =
   `ctx.add_route_definition(defs.remove(0)).await`; assert = `Ok(())` and
   `ctx.runtime_route_status("tx-route")` reports the route registered.
4. Add `route_build_fails_closed_for_a_datasource_without_a_manager`
   (prescribed test 3): arrange = context WITHOUT a `pg` manager (fresh
   builder); use a fixture naming datasource `nope`; act = parse (Ok —
   assert it, proving the phase moved) then `add_route_definition`; assert
   = `Err(CamelError::Transaction(TransactionError::ManagerMissing {
   datasource: "nope" }))` and the rendered message contains `nope`.
5. Add `auto_mode_is_unaffected_by_the_gate_move` (prescribed test 5):
   fixture with a `transacted { datasource: pg }` block whose sql step is
   `transactionMode=Auto` with `COMMIT` in the statement text
   (`sql:update t set a=1; COMMIT?datasource=pg&transactionMode=Auto`);
   context WITH the step-2 components + the `pg` manager + catalog; act =
   parse then `add_route_definition`; assert = both `Ok(())` (the Auto
   step does not join, per-arm guards stay off Auto). Second sub-case: an
   Auto step OUTSIDE any block on the same context → parse + route build
   `Ok(())`.
6. Keep all three tests free of Docker/PG: nothing polls the manager
   (direct:start never executes) and the catalog is never consulted for a
   pool.

**Tests:**
- `route_build_accepts_a_registered_datasource`: parse Ok + add_route_definition Ok on a context with registered manager + catalog.
- `route_build_fails_closed_for_a_datasource_without_a_manager`: parse Ok, then `ManagerMissing { datasource: "nope" }`, rendered text contains `nope`.
- `auto_mode_is_unaffected_by_the_gate_move`: in-block Auto with COMMIT text → parse + route build Ok; out-of-block Auto → Ok.

**Acceptance:**
- `cargo test -p camel-dsl --test transacted_load_wiring_test` exits 0 with
  all five prescribed names present.
- `cargo clippy -p camel-dsl -- -D warnings` exits 0.
- The file compiles without camel-core dev-dependency changes (camel-core is
  already a normal dependency of camel-dsl).

- [x] 1.5

### Task 1.6: camel-cli run seam — typed pass-through, testable helper

**Files:**
- `crates/camel-cli/src/commands/run.rs` (modified)
- `crates/camel-cli/src/commands/run_tests.rs` (modified)

**Steps:**
1. Extract the fail-closed route-add loop (run.rs ~553-561: the
   `for def in defs { ... ctx.add_route_definition(def) ... }` block with
   the `deployed_route_ids` accumulation) into
   `pub(crate) async fn add_routes_fail_closed(ctx: &camel_core::CamelContext, defs: Vec<camel_core::route::RouteDefinition>) -> Result<Vec<String>, LifecycleFailure>`
   in run.rs. Drive it from the same call site (behaviour identical).
2. Error mapping in the helper: on
   `Err(e)` from `add_route_definition`, keep the
   `// log-policy: system-broken` annotation directly above the
   `tracing::error!("Failed to add route '{}': {}", id, e)` line (the
   annotation is load-bearing for `cargo xtask lint-log-levels`) for every
   failure; return
   `Err(LifecycleFailure::Boot(e))` UNCHANGED (typed) when
   `matches!(e, CamelError::Transaction(_))`; otherwise keep today's wrap
   `Err(LifecycleFailure::Boot(CamelError::RouteError(format!("Failed to add route '{id}': {e}"))))`.
   Unrelated route-add failures keep their existing formatting.
3. Add the prescribed test 7 to run_tests.rs (see Tests). Model the fixture
   on the file's existing context-building tests (`boot_via_shared_wiring`
   pattern — but WITHOUT bundle boot: a plain
   `camel_config::CamelConfig` with no `[datasources]` section, or a bare
   `camel_core::CamelContext::builder().build().await` — use the simplest
   construction that yields an empty transaction registry; check what
   `run_tests.rs` already imports; if the plain duplicate leg's first add
   fails on a bare context for want of a `direct` component, register
   `camel_component_direct::DirectComponent` (already a camel-cli
   dependency) on that context, keeping the first-add `Ok` assertion).

**Tests:**
- `run_seam_preserves_the_typed_manager_missing_error`: `#[tokio::test]`; arrange = bare context (empty registry) + `camel_dsl::parse_yaml_with_threshold_and_security` of a clean block on datasource `pg` (assert parse is Ok — discovery/parse succeeded); act = `add_routes_fail_closed(&ctx, defs).await`; assert with MATCH ONLY — `LifecycleFailure` derives neither `Debug` nor `Display`, so no `expect`/`unwrap`/`format!` on the result: match `Err(LifecycleFailure::Boot(CamelError::Transaction(TransactionError::ManagerMissing { datasource }))))` and assert `datasource == "pg"` plus `e.to_string()` contains `pg` (rendered text on the inner `CamelError`). Non-transaction wrap leg (SEPARATE arrange — do NOT reuse the transacted fixture: the transacted walk fires BEFORE the duplicate check, so a transacted re-add never reaches AlreadyExists): a PLAIN route definition (e.g. `RouteDefinition::new("direct:start", vec![], ...)` with id `dup`) added twice → first `Ok`, second matches `Boot(CamelError::RouteError(msg))` with `msg.contains("Failed to add route")`.

**Acceptance:**
- `cargo test -p camel-cli --lib run_tests` exits 0.
- `cargo clippy -p camel-cli -- -D warnings` exits 0 (default features; if
  the test needs a feature gate, mirror the file's existing `#[cfg(feature
  = ...)]` conventions exactly).
- `cargo fmt --check -p camel-cli` exits 0.
- No other call sites of the removed inline loop remain (`rg "Failed to add route" crates/camel-cli/src/commands/run.rs` shows only the helper).

- [x] 1.6

### Task 1.7: camel-bundles — flip the stale boot-load assertion (declared test-only exception)

**Files:**
- `crates/camel-bundles/src/security_boot.rs` (modified — `#[cfg(test)]` unit only)

**Steps:**
1. Rename `bundle_boot_rejects_block` → `bundle_boot_loads_clean_block`.
2. Flip the body: the same YAML fixture through
   `camel_dsl::parse_yaml_with_threshold_and_security` now returns
   `Ok(defs)` with one route; assert `defs.len() == 1`. Rewrite the test
   doc-comment: the manager gate lives at route build (registration seam);
   boot load defers; the fail-closed unknown-datasource proof lives in
   camel-dsl's `route_build_fails_closed_for_a_datasource_without_a_manager`
   and the registration-seam tests in camel-core.
3. No non-test code in camel-bundles changes. If `bundle boot` has a
   non-test caller whose behaviour depends on parse rejecting (grep
   `parse_yaml_with_threshold_and_security` in camel-bundles src), report
   the finding instead of changing behaviour.

**Tests:**
- `bundle_boot_loads_clean_block`: fixture → parse → `Ok`, one route.

**Acceptance:**
- `cargo test -p camel-bundles --lib security_boot` exits 0.
- `cargo test -p camel-bundles --features security --lib security_boot`
  exits 0 (the feature the lane uses).
- `git diff --stat` for this task shows ONLY `security_boot.rs` test-module
  changes.

- [x] 1.7
