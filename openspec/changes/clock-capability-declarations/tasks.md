# Tasks: clock-capability-declarations

Environment for every task: work in `/home/shared/rust-camel-worktrees/clock-capability-declarations`; set `CARGO_TARGET_DIR=/home/shared/tmp/clock-capability-declarations/target` and `TMPDIR=/home/shared/tmp`; `$IN_NIX_SHELL` is set in the session, so run `cargo` directly.

## camel-core

### Task 1.1: Red admission tests for the CachePeekStale and Resequence clock needs

**Files:**
- `crates/camel-core/tests/cache_resequence_clock_admission_test.rs` (new)

**Steps:**
1. Create `crates/camel-core/tests/cache_resequence_clock_admission_test.rs` with a module doc comment stating its purpose (admission of `cache_peek_stale` and `resequence` routes against restricted host profiles: each step's clock need is enforced at `add_route_definition`). Copy the harness helpers verbatim-in-structure from `crates/camel-core/tests/idempotent_clock_admission_test.rs`: `restricted_providing(capabilities: &[HostCapability]) -> HostProfile` (starts from `HostProfile::restricted("shared-state").with_consumer_schemes(["direct"])`, provides each listed capability), `profile_providing_all_but(unprovided: &[HostCapability]) -> HostProfile` (provides every `HostCapability::ALL` capability except the listed ones, also with the `direct:` consumer scheme), and `async fn build_profiled(profile: HostProfile) -> (CamelContext, RouteControllerHandle)` using `CamelContext::builder().host_profile(profile).with_execution_factory(capture_and_wrap)` where the closure stores the `RouteControllerHandle` into an `Arc<Mutex<Option<RouteControllerHandle>>>` and returns `Arc::new(RuntimeExecutionAdapter::new(controller))`.
2. Add `fn cache_peek_stale_route() -> RouteDefinition`: `RouteDefinition::new("direct:swr", vec![BuilderStep::CachePeekStale { repository: Some("memory".to_string()), key: LanguageExpressionDef { language: "simple".to_string(), source: "swr-key".to_string() }, on_miss: camel_processor::PeekStaleMissPolicy::Stop }]).with_route_id("cache-peek-admission")`.
3. Add `fn resequence_route() -> RouteDefinition`: `RouteDefinition::new("direct:reseq", vec![BuilderStep::Resequence { policy_config: camel_api::ResequencePolicyConfig::default() }]).with_route_id("resequence-admission")`.
4. Write the four `#[tokio::test]` async tests listed under Tests below. Match errors as `let CamelError::HostCapability(error) = error else { panic!("admission must surface the typed variant, got {error:?}") }` and assert exactly the capability and location string named in each test's assert below, mirroring `idempotent_clock_admission_test.rs:208-227`.
5. Run the test file with `CARGO_TARGET_DIR=/home/shared/tmp/clock-capability-declarations/target cargo test -p camel-core --test cache_resequence_clock_admission_test` and record the RED transcript: the two reject tests must FAIL (the route is admitted, proving the under-declaration), the two admit tests must PASS. Include the transcript in the task report; do not modify `src/` in this task.

**Tests:** (executable spec — name, arrange, act, assert)
- `cache_peek_stale_route_rejected_without_wall_clock`: arrange a context from `profile_providing_all_but(&[HostCapability::WallClock])`; act `ctx.add_route_definition(cache_peek_stale_route()).await`; assert the call errors with `CamelError::HostCapability` containing a violation whose `requirement == HostRequirement::Capability(HostCapability::WallClock)`, `location == "steps[0].cache"` and `needed_for == "stale-while-revalidate expiry check"`. Expected BEFORE the walk fix: FAIL (route admitted — this is the red evidence for `CachePeekStale`).
- `cache_peek_stale_route_admitted_with_wall_clock`: arrange a context from `restricted_providing(&[HostCapability::SharedState, HostCapability::WallClock])`; act `ctx.add_route_definition(cache_peek_stale_route()).await`; assert it succeeds with an `expect` message naming the claimed `SharedState` + `WallClock` set. Expected BEFORE the walk fix: PASS.
- `resequence_route_rejected_without_monotonic_clock`: arrange a context from `profile_providing_all_but(&[HostCapability::MonotonicClock])`; act `ctx.add_route_definition(resequence_route()).await`; assert the error is `CamelError::HostCapability` with a violation whose `requirement == HostRequirement::Capability(HostCapability::MonotonicClock)`, `location == "steps[0].resequence"` and `needed_for == "InOut warning rate limit"`. Expected BEFORE the walk fix: FAIL (route admitted — red evidence for `Resequence`).
- `resequence_route_admitted_with_monotonic_clock`: arrange a context from `restricted_providing(&[HostCapability::BackgroundTasks, HostCapability::SharedState, HostCapability::MonotonicClock])`; act `ctx.add_route_definition(resequence_route()).await`; assert it succeeds. Expected BEFORE the walk fix: PASS.

**Acceptance:**
- `cargo test -p camel-core --test cache_resequence_clock_admission_test` compiles and runs; admit tests pass, reject tests fail with "route admitted" (red transcript captured in the task report).
- `cargo fmt --check --all` exits 0 with `CARGO_TARGET_DIR=/home/shared/tmp/clock-capability-declarations/target`.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- No file outside `crates/camel-core/tests/cache_resequence_clock_admission_test.rs` is modified.

- [x] 1.1

### Task 2.1: Declare the clocks in the walk — WallClock for CachePeekStale, MonotonicClock for Resequence

**Files:**
- `crates/camel-core/src/host_profile.rs` (modified)

**Steps:**
1. In the `BuilderStep::Resequence { .. }` arm (currently at `host_profile.rs:1194-1207`), add after the `SharedState` ("ordering buffer") declaration: `self.cap(at, "resequence", HostCapability::MonotonicClock, "InOut warning rate limit");`.
2. In the `BuilderStep::CachePeekStale { key, .. }` arm (currently at `host_profile.rs:1248-1251`), add after the `SharedState` ("cache repository") declaration: `self.cap(at, "cache", HostCapability::WallClock, "stale-while-revalidate expiry check");`.
3. Verify no other walk arm is touched and no new capability type is introduced (the diff must contain exactly the two `self.cap` additions specified in steps 1-2).
4. Run the new test file from Task 1.1: all four tests now pass (green).

**Tests:** (executable spec — re-run of the Task 1.1 suite after the fix)
- `cache_peek_stale_route_rejected_without_wall_clock`: same arrange/act as Task 1.1; assert the same violation. Expected AFTER the fix: PASS (green).
- `cache_peek_stale_route_admitted_with_wall_clock`: same arrange/act; assert success. Expected AFTER the fix: PASS.
- `resequence_route_rejected_without_monotonic_clock`: same arrange/act; assert the same violation. Expected AFTER the fix: PASS (green).
- `resequence_route_admitted_with_monotonic_clock`: same arrange/act; assert success. Expected AFTER the fix: PASS.

**Acceptance:**
- `cargo test -p camel-core --test cache_resequence_clock_admission_test` — 4 passed, 0 failed.
- `cargo test -p camel-core --lib` passes (the existing `cache_needs_shared_and_wall_clock` unit test and the rest of the walk unit tests are unchanged and still pass).
- `cargo test -p camel-core --lib --features test-support` passes (AGENTS.md COMPONENT LANES row for camel-core: the idempotent-reservation conformance suite needs the feature or the lane passes vacuously).
- `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering` passes (AGENTS.md COMPONENT LANES row triggered by camel-core; required before close, directly or through the `scripts/gates-local.sh` lane sweep).
- `cargo test -p camel-core --test admission_paths_test` passes; the four preserved canonical walk scenarios are covered by the `host_profile.rs` unit tests (re-verified via `cargo test -p camel-core --lib`) and the exhaustive `BuilderStep` match (compile-time), not by this suite.
- `cargo test -p camel-core --test host_profile_validation_test` passes.
- `cargo test -p camel-core --test peek_stale_on_miss_test` passes (native-profile `cache_peek_stale` runtime behaviour unchanged).
- `cargo test -p camel-core --test hexagonal_architecture_boundaries_test` passes.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.
- `openspec validate clock-capability-declarations --type change --json` passes (valid: true, no issues).
- The diff on `crates/camel-core/src/host_profile.rs` contains exactly the two `self.cap` additions named in steps 1-2; no other walk arm changed.

- [x] 2.1
