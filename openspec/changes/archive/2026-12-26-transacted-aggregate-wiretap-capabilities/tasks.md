# Tasks: transacted-aggregate-wiretap-capabilities

Environment for every task: work in
`/home/shared/rust-camel-worktrees/transacted-aggregate-wiretap-capabilities`;
set `CARGO_TARGET_DIR=/home/shared/tmp/transacted-aggregate-wiretap-capabilities/target`
and `TMPDIR=/home/shared/tmp`; `$IN_NIX_SHELL` is set in the session, so run
`cargo` directly. Blessed spec:
`openspec/changes/transacted-aggregate-wiretap-capabilities/` (proposal.md,
design.md, specs/host-capability-contracts/spec.md — hash
sha256:680303a9833f4748deb1405ca26d637925b1fe85fbc35d57c662511a9c56767d).

## camel-core

### Task 1.1: Red admission tests for the four missing capability declarations

**Files:**
- `crates/camel-core/tests/transacted_aggregate_wiretap_admission_test.rs` (new)

**Steps:**
1. Create the file with a module doc comment stating its purpose (admission of
   `transacted`, `aggregate` and `wire_tap` routes against restricted host
   profiles: each newly declared capability is enforced at
   `add_route_definition`). Copy the harness helper structure verbatim-in-shape
   from `crates/camel-core/tests/cache_resequence_clock_admission_test.rs`:
   imports `std::sync::Arc`; `std::time::Duration`;
   `camel_api::{CamelError, HostCapability,
   HostRequirement}`; `camel_core::{BuilderStep, CamelContext, HostProfile,
   RouteControllerHandle, RouteDefinition, RuntimeExecutionAdapter}`;
   `fn restricted_providing(capabilities: &[HostCapability]) -> HostProfile`
   starting from `HostProfile::restricted("exact-set").with_consumer_schemes(["direct"])`
   and providing each listed capability;
   `fn profile_providing_all_but(unprovided: &[HostCapability]) -> HostProfile`
   providing every `HostCapability::ALL` capability except the listed ones
   with the `direct:` consumer scheme; and
   `async fn build_profiled(profile: HostProfile) -> (CamelContext,
   RouteControllerHandle)` building via
   `CamelContext::builder().host_profile(profile).with_execution_factory(closure)`
   where the closure captures the `RouteControllerHandle` into an
   `Arc<std::sync::Mutex<Option<RouteControllerHandle>>>` and returns
   `Arc::new(RuntimeExecutionAdapter::new(controller))`.
2. Add two WireTap-specific profile helpers, because WireTap routes carry a
   producer-scheme need: `fn profile_providing_all_but_with_components(
   unprovided: &[HostCapability], component_schemes: &[&str]) -> HostProfile`
   (same as `profile_providing_all_but` but chained
   `.with_component_schemes(component_schemes.iter().copied())`) and
   `fn restricted_providing_with_components(capabilities:
   &[HostCapability], component_schemes: &[&str]) -> HostProfile` (same as
   `restricted_providing` plus the component schemes).
3. Add a Transacted fixture helper `async fn build_transacted_profiled(
   profile: HostProfile) -> (CamelContext, RouteControllerHandle)`: call
   `build_profiled(profile).await`, destructure `let (ctx, handle) =`, then on
   the context (an immutable binding — both registration calls take `&self`,
   mirroring `commands_tests.rs:1788-1797`) register the walk-seam manager and
   install the catalog BEFORE any route admission:
   `ctx.register_transaction_manager("pg", manager).expect("register pg transaction manager")`
   where `manager: Arc<dyn camel_api::transaction::TransactionManager> =
   Arc::new(WalkSeamManager { datasource: "pg" })`, and
   `ctx.install_datasource_catalog(Arc::new(PostgresUrlCatalog)).expect("install postgres datasource catalog")`;
   return `(ctx, handle)`.
   Define at file scope: `struct WalkSeamManager { datasource: &'static str }`
   implementing `camel_api::transaction::TransactionManager` with
   `fn datasource(&self) -> &str { self.datasource }`,
   `fn open_session(&self) -> camel_api::transaction::OpenSessionFuture<'_> {
   panic!("the load walk must never open a transaction session") }` and
   `fn acquire_deadline(&self) -> Duration { Duration::from_secs(1) }` (shape
   mirror of `crates/camel-core/src/lifecycle/application/commands_tests.rs:1114-1130`),
   and `struct PostgresUrlCatalog;` implementing
   `camel_api::datasource::DatasourceCatalog` with
   `fn get_config(&self, name: &str) -> Option<camel_api::datasource::DatasourceConfig>`
   returning `Some` only for `"pg"` with `db_url:
   "postgres://localhost/pg".to_string()`, `provider: Some("sqlx".to_string())`,
   `max_connections: Some(5)`, `min_connections: Some(1)`, all remaining
   fields `None` and `extra: std::collections::HashMap::new()` (shape mirror of
   `commands_tests.rs:1745-1775`; copy the exact `DatasourceConfig` field set
   from that file so the struct literal compiles). The trait has three
   required methods — `get_config`, `get_pool` and `register_factory` (only
   `close_all` has a default, `camel-api/src/datasource.rs:156-160`) — so the
   impl also carries, verbatim from `commands_tests.rs:1764-1775`:
   `fn get_pool<'a>(&'a self, _name: &'a str) ->
   camel_api::datasource::GetPoolFuture<'a> { Box::pin(async {
   Err(CamelError::Config("test catalog serves no pool".into())) }) }` and
   `fn register_factory(&self, _kind: &str, _factory: Arc<dyn
   camel_api::datasource::PoolFactory>) -> Result<(), CamelError> { Ok(()) }`.
4. Add the three route builders: `fn transacted_route() -> RouteDefinition` =
   `RouteDefinition::new("direct:tx", vec![BuilderStep::Transacted {
   datasource: "pg".to_string(), steps: vec![] }]).with_route_id("transacted-admission")`;
   `fn aggregate_route() -> RouteDefinition` = config from
   `camel_api::AggregatorConfig::correlate_by("orderId").complete_when_size(1)
   .build().expect("valid aggregator config")` then
   `RouteDefinition::new("direct:agg", vec![BuilderStep::Aggregate { config }]).with_route_id("aggregate-admission")`;
   `fn wire_tap_route() -> RouteDefinition` =
   `RouteDefinition::new("direct:wt", vec![BuilderStep::WireTap { uri:
   "mock:tap".to_string() }]).with_route_id("wire-tap-admission")`.
5. Write the seven `#[tokio::test]` async tests listed under Tests below.
   Match errors as `let CamelError::HostCapability(error) = error else {
   panic!("admission must surface the typed variant, got {error:?}") };` and
   assert exactly the capability, `location` and `needed_for` named in each
   test (mirroring `cache_resequence_clock_admission_test.rs:100-144`). The
   two WireTap tests destructure `let (mut ctx, _handle) =
   build_profiled(profile).await;` because
   `register_component` takes `&mut self` (`context.rs:645`), then call
   `ctx.register_component(camel_component_mock::MockComponent::new())`
   before admitting the route. The other five tests keep the immutable
   `let (ctx, _handle)` binding.
6. Run
   `CARGO_TARGET_DIR=/home/shared/tmp/transacted-aggregate-wiretap-capabilities/target cargo test -p camel-core --test transacted_aggregate_wiretap_admission_test`
   and record the RED transcript in the task report. Red acceptance
   predicate: the test binary exits NONZERO with exactly three passes and
   four named failures — each of the four reject tests FAILS because
   `expect_err` PANICS on the `Ok(())` that admission returns today (the
   panic message is the test's own "route admitted" expect message), proving
   the under-declaration; each of the three admit tests PASSES. Do not modify
   `src/` in this task. If a reject test fails for a reason other than the
   `expect_err` panic (for example a compile error or an unrelated error
   variant), stop and report the transcript instead of adjusting assertions.

**Tests:** (executable spec — name, arrange, act, assert; command for all:
`cargo test -p camel-core --test transacted_aggregate_wiretap_admission_test`)
- `transacted_route_rejected_without_monotonic_clock`: arrange context from
  `build_transacted_profiled(profile_providing_all_but(&[HostCapability::MonotonicClock])).await`;
  act `ctx.add_route_definition(transacted_route()).await`; assert the call
  errors with `CamelError::HostCapability` containing a violation whose
  `requirement == HostRequirement::Capability(HostCapability::MonotonicClock)`,
  `location == "steps[0].transacted"` and `needed_for == "block/open deadline
  clock"`. Expected BEFORE the fix: FAIL (route admitted — red evidence for
  the Transacted clock under-declaration).
- `transacted_route_rejected_without_async_sleep`: arrange context from
  `build_transacted_profiled(profile_providing_all_but(&[HostCapability::AsyncSleep])).await`;
  act `ctx.add_route_definition(transacted_route()).await`; assert the typed
  error with violation `requirement ==
  HostRequirement::Capability(HostCapability::AsyncSleep)`, `location ==
  "steps[0].transacted"`, `needed_for == "block/open deadline sleep"`.
  Expected BEFORE the fix: FAIL (route admitted — red evidence for the
  Transacted sleep under-declaration).
- `transacted_route_admitted_with_exact_declared_set`: arrange context from
  `build_transacted_profiled(restricted_providing(&[HostCapability::Transactions,
  HostCapability::MonotonicClock, HostCapability::AsyncSleep])).await`; act
  `ctx.add_route_definition(transacted_route()).await`; assert success with
  `expect("transacted claims exactly Transactions + MonotonicClock +
  AsyncSleep")`. Expected BEFORE the fix: PASS.
- `aggregate_route_rejected_without_async_sleep`: arrange context from
  `build_profiled(profile_providing_all_but(&[HostCapability::AsyncSleep])).await`;
  act `ctx.add_route_definition(aggregate_route()).await`; assert the typed
  error with violation `requirement ==
  HostRequirement::Capability(HostCapability::AsyncSleep)`, `location ==
  "steps[0].aggregate"`, `needed_for == "timeout task sleep / shutdown
  handoff timeout"`. Expected BEFORE the fix: FAIL (route admitted — red
  evidence for the Aggregate sleep under-declaration).
- `aggregate_route_admitted_with_exact_declared_set`: arrange context from
  `build_profiled(restricted_providing(&[HostCapability::BackgroundTasks,
  HostCapability::MonotonicClock, HostCapability::SharedState,
  HostCapability::AsyncSleep])).await`; act
  `ctx.add_route_definition(aggregate_route()).await`; assert success with
  `expect("aggregate claims exactly BackgroundTasks + MonotonicClock +
  SharedState + AsyncSleep")`. Expected BEFORE the fix: PASS.
- `wire_tap_route_rejected_without_async_sleep`: arrange context from
  `build_profiled(profile_providing_all_but_with_components(&[HostCapability::AsyncSleep],
  &["mock"])).await`, then `ctx.register_component(camel_component_mock::MockComponent::new())`;
  act `ctx.add_route_definition(wire_tap_route()).await`; assert the typed
  error with violation `requirement ==
  HostRequirement::Capability(HostCapability::AsyncSleep)`, `location ==
  "steps[0].wire_tap"`, `needed_for == "shutdown drain grace timeout"`.
  Expected BEFORE the fix: FAIL (route admitted — red evidence for the
  WireTap sleep under-declaration).
- `wire_tap_route_admitted_with_exact_declared_set`: arrange context from
  `build_profiled(restricted_providing_with_components(&[HostCapability::DetachedTasks,
  HostCapability::AsyncSleep], &["mock"])).await`, then
  `ctx.register_component(camel_component_mock::MockComponent::new())`; act
  `ctx.add_route_definition(wire_tap_route()).await`; assert success with
  `expect("wire_tap claims exactly DetachedTasks + AsyncSleep")`. Expected
  BEFORE the fix: PASS.

**Acceptance:**
- The new test file compiles and runs to a NONZERO exit: exactly 4 reject
  tests FAIL via the `expect_err` panic (message names the route as admitted
  — red evidence) and exactly 3 admit tests PASS — red transcript recorded in
  the task report. Task 1.2 must not start before this predicate holds.
- `cargo fmt --check --all` exits 0.
- No `src/` files modified: `git status --short crates/camel-core/src` is
  empty after this task.

- [x] 1.1

### Task 1.2: Declare the four capabilities and turn the tests green

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified)

**Steps:**
1. Implement the four capability declarations required by the MODIFIED
   requirement "Classified processor representation and the normative walk"
   in the blessed delta (`specs/host-capability-contracts/spec.md`), exactly
   as its three amended walk-table rows state:
2. In the `BuilderStep::WireTap` arm (around line 816), after the existing
   `self.cap(at, "wire_tap", HostCapability::DetachedTasks, "detached tap")`
   call, add:
   `self.cap(at, "wire_tap", HostCapability::AsyncSleep, "shutdown drain grace timeout");`
   Keep the existing `self.uri(at, "wire_tap", uri, "tap target")` line
   unchanged.
3. In the `BuilderStep::Aggregate` arm (around line 1111), after the existing
   `self.cap(at, "aggregate", HostCapability::SharedState, "buckets")` line,
   add:
   `self.cap(at, "aggregate", HostCapability::AsyncSleep, "timeout task sleep / shutdown handoff timeout");`
   Keep the existing `BackgroundTasks` and `MonotonicClock` declarations and
   the completion-condition closure check unchanged.
4. In the `BuilderStep::Transacted` arm (around line 1275), after the existing
   `self.cap(at, "transacted", HostCapability::Transactions, "interactive transaction")`
   call, add:
   `self.cap(at, "transacted", HostCapability::MonotonicClock, "block/open deadline clock");`
   and
   `self.cap(at, "transacted", HostCapability::AsyncSleep, "block/open deadline sleep");`
   Keep the `self.steps(steps, &format!("{at}.transacted.steps"))` line
   unchanged. Do not add `BackgroundTasks` to this arm.
5. Update the unit test `transacted_needs_transactions`
   (`host_profile.rs:2440`): change the `assert_eq!` to
   `capabilities_at(&needs, "steps[0].transacted")` equal to
   `BTreeSet::from([HostCapability::Transactions, HostCapability::MonotonicClock,
   HostCapability::AsyncSleep])` (the `needs_for` input
   `BuilderStep::Transacted { datasource: "pg".to_string(), steps: vec![] }`
   stays as it is).
6. Update the unit test `aggregate_needs_shared_state_background_and_clock`
   (`host_profile.rs:2405`): change the `assert_eq!` to compare
   `capabilities_at(&needs, "steps[0].aggregate")` with
   `BTreeSet::from([HostCapability::BackgroundTasks,
   HostCapability::MonotonicClock, HostCapability::SharedState,
   HostCapability::AsyncSleep])` so the expected set is the existing three
   capabilities plus `AsyncSleep` (the config construction
   `camel_api::AggregatorConfig::correlate_by("orderId")
   .complete_when_size(1).build()` stays as it is).
7. Update the unit test `wire_tap_needs_detached_tasks`
   (`host_profile.rs:2366`): keep the existing `DetachedTasks` and
   `Component("mock")` assertions and add one more assertion on the same
   `step_needs` slice:
   `assert!(step_needs.iter().any(|need| need.kind ==
   NeedKind::Capability(HostCapability::AsyncSleep) && need.needed_for ==
   "shutdown drain grace timeout"), "{needs:?}");`
8. Run the green verification in this order and record the transcript in the
   task report:
   `CARGO_TARGET_DIR=/home/shared/tmp/transacted-aggregate-wiretap-capabilities/target cargo test -p camel-core --test transacted_aggregate_wiretap_admission_test`
   (all 7 pass),
   `cargo test -p camel-core --lib` (unit test updates compile and pass),
   `cargo test -p camel-core --lib --features test-support` (the declared
   camel-core lane: `--lib` without the feature passes vacuously),
   `cargo test -p camel-dsl --test host_capability_parity_test` (expected
   green — it asserts violation presence, not exact sets; if it fails, report
   the failure and stop instead of editing the parity test),
   `cargo test -p camel-core --test cache_resequence_clock_admission_test`
   (sibling admission suite unaffected),
   `cargo test -p camel-core --test admission_paths_test`,
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
   `cargo clippy -p camel-core --all-targets -- -D warnings`,
   `cargo fmt --check --all`.

**Tests:** (executable spec — the tests this task makes green)
- `transacted_route_rejected_without_monotonic_clock` (from Task 1.1): now
  asserts the typed `MonotonicClock` violation — must PASS.
- `transacted_route_rejected_without_async_sleep` (from Task 1.1): now
  asserts the typed `AsyncSleep` violation at `steps[0].transacted` — must
  PASS.
- `transacted_route_admitted_with_exact_declared_set` (from Task 1.1): must
  still PASS (no over-declaration: the profile provides exactly the declared
  set).
- `aggregate_route_rejected_without_async_sleep` (from Task 1.1): must PASS.
- `aggregate_route_admitted_with_exact_declared_set` (from Task 1.1): must
  still PASS.
- `wire_tap_route_rejected_without_async_sleep` (from Task 1.1): must PASS.
- `wire_tap_route_admitted_with_exact_declared_set` (from Task 1.1): must
  still PASS.
- `transacted_needs_transactions`, `aggregate_needs_shared_state_background_and_clock`,
  `wire_tap_needs_detached_tasks` (unit tests in `host_profile.rs`): must
  PASS with the updated expectations.
- `cache_resequence_clock_admission_test` (existing sibling suite): must
  still PASS unchanged.

**Acceptance:**
- `cargo test -p camel-core --test transacted_aggregate_wiretap_admission_test`
  passes 7/7.
- `cargo test -p camel-core --lib` and
  `cargo test -p camel-core --lib --features test-support` pass.
- `cargo test -p camel-dsl --test host_capability_parity_test` passes.
- The three regression commands listed in step 8 each pass explicitly:
  `cargo test -p camel-core --test cache_resequence_clock_admission_test`
  (canonical CachePeekStale/Resequence scenarios of the modified requirement
  "Classified processor representation and the normative walk"),
  `cargo test -p camel-core --test admission_paths_test`, and
  `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- The only modified `src/` file is `crates/camel-core/src/host_profile.rs`:
  `git status --short crates/camel-core/src` names exactly that path.
- `openspec validate transacted-aggregate-wiretap-capabilities --type change
  --json` still exits valid with zero issues.

- [x] 1.2
