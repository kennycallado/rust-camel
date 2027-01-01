# Tasks: routing-slip-hop-cap

### Task 1.1: Add `max_hops` to `RoutingSlipConfig`

**Files:**
- `crates/camel-api/src/routing_slip.rs` (modified)

**Steps:**
1. Add a documented public constant above `RoutingSlipConfig`:
   `pub const DEFAULT_MAX_HOPS: usize = 1_000;` with a doc comment stating it
   is the default cap on the number of hops a routing slip may contain and is
   the single source for the DSL default.
2. Add `pub max_hops: usize` as the last field of `RoutingSlipConfig`, with a
   doc comment stating the routing slip processor counts non-empty trimmed
   segments before any cache lookup or endpoint resolution and fails with
   `ProcessorError` above this cap.
3. In `RoutingSlipConfig::new`, initialize `max_hops: DEFAULT_MAX_HOPS`.
4. Add a documented builder method `pub fn max_hops(mut self, cap: usize) -> Self`
   that sets `self.max_hops = cap` and returns `self`.
5. Add `.field("max_hops", &self.max_hops)` to the `Debug` impl after
   `ignore_invalid_endpoints`.
6. Write the two new unit tests FIRST, run them to confirm failure, then apply
   steps 1-5 until they pass.

**Tests:** (executable spec — name, arrange, act, assert)
- `routing_slip_default_max_hops_is_1000`: arrange `RoutingSlipConfig::new(noop_expr())` → act read `cfg.max_hops` → assert equals `DEFAULT_MAX_HOPS` and equals `1_000`.
- `routing_slip_max_hops_builder_overrides_and_debug_lists_field`: arrange `RoutingSlipConfig::new(noop_expr()).max_hops(4)` → act read `cfg.max_hops` and `format!("{cfg:?}")` → assert `cfg.max_hops == 4` and the debug string contains `max_hops` and `4`.
- Command: `cargo test -p camel-api --lib routing_slip`

**Acceptance:**
- `cargo test -p camel-api --lib routing_slip` exits 0 with the two new tests passing.
- `cargo clippy -p camel-api --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0 for the file.
- Doc comments present on `DEFAULT_MAX_HOPS`, the `max_hops` field, and the `max_hops` method.

- [x] 1.1

### Task 1.2: Enforce the hop cap before any resolver or cache lookup

**Files:**
- `crates/camel-processor/src/routing_slip.rs` (modified)

**Steps:**
1. In `RoutingSlipService::call`, after the slip string is resolved and before
   the `for uri in slip.split(...)` loop, compute:
   `let hops = slip.split(&config.uri_delimiter).map(str::trim).filter(|s| !s.is_empty()).count();`
2. If `hops > config.max_hops`, return
   `Err(CamelError::ProcessorError(format!("Routing slip exceeded max hops ({}): slip contained {} URIs", config.max_hops, hops)))`.
   The guard must run before any `pipeline.resolve` call, hence before any
   endpoint cache lookup. Leave the existing loop unchanged.
3. Build the test helpers: a resolver that pushes each requested URI into an
   `Arc<Mutex<Vec<String>>>` and returns producers that push their own URI into
   an `Arc<Mutex<Vec<String>>>`; each test constructs a fresh
   `RoutingSlipService` (cold cache) unless stated otherwise. Write all ten
   tests FIRST (after Task 1.1 has landed the `max_hops` field, so the crate
   compiles). Expected red subset before steps 1-2: the five guard tests
   `routing_slip_cap_four_rejects_five_hops_with_zero_resolver_and_producer_calls`,
   `routing_slip_default_cap_rejects_1001_hops_with_zero_resolver_calls`,
   `routing_slip_invalid_destination_counts_and_cached_endpoint_reused` (cap-2
   leg), `routing_slip_custom_delimiter_counts_hops`, and
   `routing_slip_zero_cap_rejects_one_hop` must FAIL. The other five
   (`cap_four_accepts_four_hops_in_order`,
   `empty_and_whitespace_segments_do_not_count`,
   `invalid_destination_stops_slip_without_later_dispatch`,
   `producer_error_stops_slip_without_later_dispatch`,
   `zero_cap_accepts_empty_slip`) characterize the existing at-cap loop and
   pass once the crate compiles; they guard against regressions from steps
   1-2. Then apply steps 1-2 until all ten pass.

**Tests:** (executable spec — name, arrange, act, assert)
- `routing_slip_cap_four_rejects_five_hops_with_zero_resolver_and_producer_calls`: arrange slip `mock:a,mock:b,mock:c,mock:d,mock:e` (cap 4) → act call service → assert `Err(CamelError::ProcessorError)` whose message contains `Routing slip`, `4`, `5`, and none of `mock:a`..`mock:e`; resolver calls empty and producer calls empty.
- `routing_slip_cap_four_accepts_four_hops_in_order`: arrange fresh service, slip `mock:a,mock:b,mock:c,mock:d` (cap 4) → act call → assert `Ok`, resolver calls exactly `["mock:a","mock:b","mock:c","mock:d"]`, producer calls exactly the same ordered list.
- `routing_slip_default_cap_rejects_1001_hops_with_zero_resolver_calls`: arrange default config (no `max_hops` override) and slip built from `DEFAULT_MAX_HOPS + 1` distinct `mock:k{i}` URIs → act call → assert `Err(ProcessorError)` message contains `Routing slip`, `1000`, `1001`; resolver calls empty, producer calls empty.
- `routing_slip_empty_and_whitespace_segments_do_not_count`: arrange slip `"mock:a,,  ,mock:b,mock:c,mock:d,"` (cap 4) → act call → assert `Ok`, resolver calls `["mock:a","mock:b","mock:c","mock:d"]`, producer calls equal that list.
- `routing_slip_invalid_destination_counts_and_cached_endpoint_reused`: arrange slip `mock:a,missing:x,mock:a` with `ignore_invalid_endpoints(true)`, resolver returns a counting producer for `mock:a` and `None` for `missing:x`; two FRESH service instances → act call cap-2 instance then cap-3 instance → assert cap 2 fails with `ProcessorError` containing `Routing slip`, `2`, `3` and zero resolver/producer calls; cap 3 returns `Ok`, resolver calls exactly `["mock:a","missing:x"]`, producer calls exactly `["mock:a","mock:a"]`.
- `routing_slip_invalid_destination_stops_slip_without_later_dispatch`: arrange fresh service, cold cache, `ignore_invalid_endpoints(false)`, cap 3, slip `mock:a,missing:x,mock:b` → act call → assert `Err(ProcessorError)` message contains `Invalid endpoint`; resolver calls exactly `["mock:a","missing:x"]`; producer calls exactly `["mock:a"]` (mock:b neither resolved nor called).
- `routing_slip_producer_error_stops_slip_without_later_dispatch`: arrange fresh service, cold cache, cap 3, slip `mock:a,mock:fail,mock:b`, recording producers, where `mock:fail` returns `CamelError::ProcessorError("sentinel producer failure")` → act call → assert `Err(CamelError::ProcessorError(msg))` with `msg == "sentinel producer failure"`; resolver calls exactly `["mock:a","mock:fail"]`; producer calls exactly `["mock:a","mock:fail"]` (mock:b neither resolved nor called).
- `routing_slip_custom_delimiter_counts_hops`: arrange fresh service, `uri_delimiter("|")`, cap 4, slip `mock:a|mock:b|mock:c|mock:d|mock:e` → act call → assert `Err(ProcessorError)` containing `Routing slip`, `4`, `5` and none of the `mock:` URIs; zero resolver and producer calls.
- `routing_slip_zero_cap_rejects_one_hop`: arrange fresh service, cap 0, slip `mock:a` → act call → assert `Err(ProcessorError)` containing `Routing slip`, `0`, `1`; zero resolver and producer calls.
- `routing_slip_zero_cap_accepts_empty_slip`: arrange fresh service, cap 0, slip `",  ,"` → act call → assert `Ok` with zero resolver and producer calls.
- Command: `cargo test -p camel-processor --lib routing_slip`

**Acceptance:**
- `cargo test -p camel-processor --lib routing_slip` exits 0; all existing routing-slip tests (`routing_slip_cache_hit`, `routing_slip_invalid_endpoint_error`, `routing_slip_ignore_invalid_endpoint`, `routing_slip_target_error_fails_step`, order/mutation/delimiter tests) still pass unchanged.
- `cargo clippy -p camel-processor --all-targets -- -D warnings` exits 0.
- No `unwrap()` added outside tests; no sleeps.

- [x] 1.2

### Task 1.3: Expose `max_hops` in the DSL and thread it through camel-core plumbing

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified)
- `crates/camel-dsl/src/model.rs` (modified)
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/src/parity_tests.rs` (modified only if a fixture needs the new field)
- `crates/camel-core/src/lifecycle/application/route_definition.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/step_resolution.rs` (modified fixture only)
- `crates/camel-core/src/transacted_walk.rs` (modified fixtures only)
- `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs` (modified fixture only)
- `crates/camel-core/tests/expression_failure_propagation_test.rs` (modified fixture only)
- `crates/camel-core/tests/route_interception/dynamic_sends.rs` (modified fixture only)

**Steps:**
1. In `route_ast.rs`, import `camel_api::routing_slip::DEFAULT_MAX_HOPS`; add
   `#[serde(default = "default_max_hops")] pub max_hops: usize` to
   `RoutingSlipData` (after `ignore_invalid_endpoints`), and add
   `fn default_max_hops() -> usize { DEFAULT_MAX_HOPS }` next to
   `default_max_iterations`. No duplicate `1000` literal.
2. In `model.rs`, add `pub max_hops: usize` to `RoutingSlipStepDef`.
3. In `yaml.rs`, destructure `max_hops` from `RoutingSlipData` and copy it into
   `RoutingSlipStepDef`.
4. In `compile.rs`, destructure `max_hops` from `RoutingSlipStepDef` and pass
   `max_hops` into `BuilderStep::DeclarativeRoutingSlip`. Update existing
   `RoutingSlipStepDef` test literals (`compile.rs:6280`, `compile.rs:7001`)
   with `max_hops: 1000`.
5. In camel-core `route_definition.rs`, add `max_hops: usize` to
   `BuilderStep::DeclarativeRoutingSlip`; initialize `max_hops: 1000` in the
   `DeclarativeRoutingSlip` Debug fixture literal (`route_definition.rs:1861-1866`)
   so it compiles; update its Debug assertion expected string to
   `"DeclarativeRoutingSlip { expression: LanguageExpressionDef { language: \"simple\", source: \"${body}\" }, uri_delimiter: \",\", cache_size: 1000, ignore_invalid_endpoints: false, max_hops: 1000 }"`
   and update the `RoutingSlip` config Debug expected string (`:1649`) to
   include `max_hops: 1000` at the end.
6. In camel-core `step_compilers/routing.rs`, destructure `max_hops` in the
   `DeclarativeRoutingSlip` arm and add `.max_hops(max_hops)` to the
   `RoutingSlipConfig` builder chain.
7. Add `max_hops: 1000` to the `DeclarativeRoutingSlip` fixture literals in
   `step_resolution.rs`, `transacted_walk.rs` (two fixtures),
   `route_controller_tests.rs`, `expression_failure_propagation_test.rs`, and
   `route_interception/dynamic_sends.rs`. Do not change any assertion semantics
   outside the Debug strings above.
8. Write the two new camel-dsl tests FIRST (they will not compile until steps
   1-4 land, which is the red state), then complete steps 1-7.

**Tests:** (executable spec — name, arrange, act, assert)
- `routing_slip_yaml_max_hops_defaults_and_overrides`: arrange YAML routes `- routing_slip: { simple: "${body}", max_hops: 4 }` and `- routing_slip: { simple: "${body}" }` → act parse via `crate::yaml::parse_yaml` and compile each → assert first compiles to `DeclarativeRoutingSlip { max_hops: 4, .. }` and second to `max_hops: 1000`.
- `routing_slip_yaml_route_max_hops_reaches_processor`: arrange a `CamelContext` with `MockComponent` and `DirectComponent` registered, a compiled YAML route `from: "direct:in"` with `- routing_slip: { simple: "${header.slip}", max_hops: 4 }` using mock destinations `mock:a..mock:e`, context started; build a helper that reads `get_arrival_indices().await` for each of the five mock endpoints, treating an endpoint that was never created as zero arrivals, and returns the merged (index, endpoint-name) pairs → act send an exchange with header `slip = "mock:a,mock:b,mock:c,mock:d,mock:e"` → assert the result is `Err(CamelError::ProcessorError(msg))` (if the route error path wraps it, unwrap the route error and assert the inner variant is `ProcessorError`), with `msg` containing `Routing slip`, `4`, `5` and not `mock:`, AND assert the helper reports NO arrivals across all five mocks; then send an exchange with header `slip = "mock:a,mock:b,mock:c,mock:d"` → assert the result is `Ok`, and after the reply inspect all five mocks again via the helper: sort the (index, endpoint-name) pairs and assert the endpoint-name sequence is exactly `["a","b","c","d"]` (so `mock:e` has zero arrivals).
- Command: `cargo test -p camel-dsl --lib routing_slip`

**Acceptance:**
- `cargo test -p camel-dsl --lib routing_slip` exits 0.
- `cargo test -p camel-core --lib --features test-support` exits 0.
- `cargo test -p camel-core --test expression_failure_propagation_test --features lang-rhai,lang-jsonpath` (feature-gated suite; plain run executes 0 tests) and `cargo test -p camel-core --test route_interception_test` exit 0.
- `cargo clippy -p camel-dsl -p camel-core --all-targets -- -D warnings` exits 0.
- The variant change and both sides land in one commit.

- [x] 1.3

### Task 1.4: Cover builder `max_hops` through `routing_slip_with_config`

**Files:**
- `crates/camel-builder/src/lib.rs` (modified)

**Steps:**
1. Add a unit test that builds a route with `routing_slip_with_config` and a
   `RoutingSlipConfig` carrying `.max_hops(7)`; assert the resulting
   `BuilderStep::RoutingSlip { config }` has `config.max_hops == 7`.
2. This is a characterization test: after Task 1.1 has landed the `max_hops`
   config field, it is expected to compile and PASS on its first run because
   `routing_slip_with_config` already stores the config verbatim (no new
   RouteBuilder method is added; the config builder owns the override).

**Tests:** (executable spec — name, arrange, act, assert)
- `routing_slip_with_config_preserves_max_hops`: arrange `RouteBuilder::from("direct:start").route_id("routing-slip-max-hops-test").routing_slip_with_config(RoutingSlipConfig::new(TargetSource::Sync(Arc::new(|_| Some("mock:a".into())))).max_hops(7))` → act `.build().unwrap()` → assert `route.steps()[0]` is `BuilderStep::RoutingSlip { config }` with `config.max_hops == 7`.
- Command: `cargo test -p camel-builder --lib routing_slip`

**Acceptance:**
- `cargo test -p camel-builder --lib routing_slip` exits 0.
- `cargo clippy -p camel-builder --all-targets -- -D warnings` exits 0.

- [x] 1.4

### Task 1.5: Regenerate route schema, TS types, and camel-lint copy

**Files:**
- `schemas/dsl/route-schema.json` (modified, generated)
- `schemas/ts/RoutingSlipData.ts` (modified, generated)
- `crates/camel-lint/schema/route-schema.json` (modified, synced)

**Steps:**
1. From the worktree with
   `CARGO_TARGET_DIR=/home/shared/tmp/routing-slip-hop-cap/target TMPDIR=/home/shared/tmp`,
   run `cargo xtask schema`.
2. Verify `schemas/dsl/route-schema.json` `$defs.RoutingSlipData.properties.max_hops`
   is `{ "default": 1000, "format": "uint", "minimum": 0, "type": "integer" }`
   and `schemas/ts/RoutingSlipData.ts` contains `max_hops: number`.
3. Verify `crates/camel-lint/schema/route-schema.json` is byte-identical to
   `schemas/dsl/route-schema.json`.
4. Do not hand-edit any generated file. Run
   `cargo xtask schema --check` and confirm exit 0.

**Tests:** (schema parity is the gate)
- `cargo xtask schema --check` → exits 0 and prints `OK: all schemas and TS types match.`
- `cargo test -p camel-lint` → exits 0.

**Acceptance:**
- `cargo xtask schema --check` exits 0.
- `cargo test -p camel-lint` exits 0.
- Exactly the three generated files changed in this commit.

- [x] 1.5

### Task 1.6: Scope audit before park

**Files:**
- (no file edits)

**Steps:**
1. From the worktree root, run:
   `{ git diff --name-only --no-renames $(git merge-base HEAD main); git diff --name-only; git ls-files --others --exclude-standard; }`
2. Confirm every path is under the order's allowed crates/files + Amendment 1:
   `crates/camel-api/**`, `crates/camel-processor/**`, `crates/camel-dsl/**`,
   `crates/camel-builder/**`, `crates/camel-core/src/lifecycle/application/route_definition.rs`,
   `crates/camel-core/src/lifecycle/adapters/step_compilers/routing.rs`,
   `crates/camel-core/src/lifecycle/adapters/step_resolution.rs`,
   `crates/camel-core/src/transacted_walk.rs`,
   `crates/camel-core/src/lifecycle/adapters/route_controller_tests.rs`,
   `crates/camel-core/tests/expression_failure_propagation_test.rs`,
   `crates/camel-core/tests/route_interception/dynamic_sends.rs`,
   `schemas/**`, `crates/camel-lint/schema/**`,
   `openspec/changes/routing-slip-hop-cap/**`.
3. If any path is outside that list, stop and park `blocked: scope-stop`
   naming the exact file. Otherwise record the audited path list for the park
   report.
4. Before park, run the full touched-crate lanes and gate sweep from the
   worktree with `CARGO_TARGET_DIR=/home/shared/tmp/routing-slip-hop-cap/target`
   and `TMPDIR=/home/shared/tmp` exported: `cargo fmt --check --all`,
   `cargo clippy -p camel-api -p camel-processor -p camel-dsl -p camel-builder -p camel-core --all-targets -- -D warnings`,
   `cargo test -p camel-api`, `cargo test -p camel-processor`,
   `cargo test -p camel-dsl`, `cargo test -p camel-builder`,
   `cargo test -p camel-core --lib --features test-support`,
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
   `cargo test -p camel-core --test expression_failure_propagation_test` and
   `cargo test -p camel-core --test expression_failure_propagation_test --features lang-rhai,lang-jsonpath`,
   `cargo test -p camel-core --test route_interception_test`,
   `cargo test -p camel-lint`, `cargo build --workspace`,
   `cargo xtask schema --check`,
   `openspec validate routing-slip-hop-cap --type change --strict --json`,
   and `bash scripts/gates-local.sh` (exit 0). Record every exit code and
   enumerate skipped/N/A gates in the park report.

**Tests:** (none — audit + lane sweep step)

**Acceptance:**
- Every path in the combined diff/untracked list is inside the allowed set and
  the audit output is recorded in the park report.
- All touched-crate lanes listed in step 4 and `bash scripts/gates-local.sh`
  exit 0 with their exit codes recorded.

- [x] 1.6
