# Tasks: rhai-binding-plan

Implementation plan for the blessed spec (round-5 blessed hash
`789e47b6…`, commit 380e13684 — AMENDMENT 4 removed reader reachability
from the binding analysis). Two delivery phases per `design.md ## Phases`.
This revision folds the plan-bless fixes in: phase-1 production wiring is
ATOMIC (plan application and JSON-backed readers land in the same
checkpoint), the owned-key micro-opt is recorded as DROPPED, and the
harness adaptations are pinned.

Key integration points (verified): `RhaiLanguage::create_mutating_expression`
(`lib.rs:1501`, single compile at `OptimizationLevel::Simple` — `Fn("x")`
literals are lowered to optimized `DynamicConstant` FnPtr payloads at this
level), `RhaiMutatingExpression::evaluate` (`lib.rs:1383`, clones owned
fields, `spawn_blocking`), `eval_mut_sync` (`lib.rs:937`; current inbound
order is HEADERS, then PROPERTIES, then BODY — `lib.rs:944-957`; both scope
map types are validated before either diff — `lib.rs:996-1014`),
`register_snapshot_readers` (`lib.rs:775`, read-only engine, untouched),
counters: `CONVERT_NODE_VISITS`/`convert_node_visits()` (`converter.rs`,
test-only), `DIFF_ENGINE_EVALS`/`diff_node_visits()` (`transaction.rs`,
test-only). Existing counter tests to migrate: `lib.rs:6018-6138`
(each-eval/repeated-eval convert-once pins), `lib.rs:6337-6375`
(`diff_counter_counts_the_full_walk_today`), `lib.rs:1654-1678`
(script-step has-only presence reads — would break if pruning landed without
the JSON-backed readers, which is why phase 1 is atomic).

## Phase 1: the plan and the bind

### Task 1.1 — BindingPlan types and the AST-surface walk (analyzer; test-gated)

- Files:
  - `crates/languages/camel-language-rhai/src/binding_plan.rs` (new)
  - `crates/languages/camel-language-rhai/src/lib.rs` (modified: `mod
    binding_plan;` declaration only)
- Steps:
  1. In `binding_plan.rs`, define:
     - `pub(crate) enum ContainerPlan { Skip, Pruned(BTreeSet<String>), Full }`
       with `#[derive(Debug, Clone, PartialEq, Eq)]`.
     - `pub(crate) struct ContainerFlags { pub properties: bool, pub headers:
       bool, pub body: bool }` with `#[derive(Debug, Clone, Copy, PartialEq,
       Eq)]`, a `pub(crate) const ALL_TRUE: ContainerFlags`, and per-container
       accessors (`fn get(&self, container) -> bool`). Phase 1 computes
       `ALL_TRUE`; the strict read-only proof is Task 2.1.
     - `pub(crate) struct BindingPlan { pub properties: ContainerPlan, pub
       headers: ContainerPlan, pub body: ContainerPlan, pub may_mutate:
       ContainerFlags }` with `#[derive(Debug, Clone, PartialEq, Eq)]` —
       explicitly NOT `Copy` (`ContainerPlan` owns a `BTreeSet`) — plus
       `#[cfg(test)] pub(crate) fn all_full()` (every container `Full`,
       `may_mutate = ALL_TRUE`), test-only unless a production caller
       appears, used by the oracle and size-limit tests.
  2. Implement `impl BindingPlan { pub(crate) fn compute(ast: &AST) ->
     BindingPlan }`. THE BINDING DECISION IS COMPUTED FROM EXACTLY THREE
     INPUTS (AMENDMENT 4 — reader calls, `Fn` constructors, `call`/`fp.call`
     dispatch, callbacks, and string coercion are NOT binding inputs: the
     readers are JSON-backed and answer from the pre-run state under any
     plan). Walk `AST::statements()` and every hoisted fn-def body
     (`AST::iter_fn_def()`; a recursive descent is used instead of
     `ast.walk` because chain classification needs the ANCESTOR ROLE inside
     right-nested `Dot`/`Index` chains) and classify:
     - input (a), `Expr::Variable` nodes carrying a container name:
       * a chain whose first link is `Expr::Property` or an `Expr::Index`
         with a string-constant RHS, with no assignment rooted at the
         container, no method call anywhere on the chain, no chain suffix
         passed as a call argument (`Expr::FnCall`/`Expr::MethodCall` args
         and `Stmt::FnCall` — rhai operators are `FnCall`s, so a
         container-rooted chain as an operator operand IS a call
         argument), and no `for`-in source chain rooted at the container,
         collects that first-link key into `Pruned`; links below the first
         literal link may be any non-method read shape (the value bound
         for that key is complete). The walk descends into composite
         literals (`Expr::Array`, `Expr::Map`) and classifies their
         sub-expressions element-by-element; interpolated strings are
         deliberately NOT descended — they are the unclassified fallthrough
         anchor. A subscript operand of a chain link
         (`properties.a[headers.k]`) is visited separately as its own
         chain (both containers classify independently);
       * every other Variable use is `Full` for that container: bare use,
         any assignment rooted at it (reuse the `assignment_root` descent
         pattern from `lib.rs` for `Expr::Index`/`Expr::Dot` targets), any
         `Expr::MethodCall` receiver chain rooted at it, any chain rooted
         at it passed as a call argument, any `for`-in source chain rooted
         at it, any dynamic first-link index;
     - input (b), binders of the container name: `Stmt::Var` (with
       `ASTFlags::CONSTANT` marking const), BOTH binds of `Stmt::For` (loop
       variable and the optional counter), fn-def and closure parameters
       via the hoisted fn-def metadata (`AST::iter_functions()`), closure
       captures (any container `Expr::Variable` inside a closure body),
       `Stmt::Share`, and `try`/`catch` binders (`Stmt::TryCatch` catch
       variable) — any of these bound to a container name force `Full` for
       that container;
     - input (c), `is_def_var`: ANY call, any argument shape, forces `Full`
       for ALL THREE containers (the argument can be computed; the call
       answers `scope.contains`, which the plan would change);
     - `body` never emits `Pruned` (an internal clamp maps any body
       `Pruned` to `Full`);
     - any node shape the walk does not expressly recognise (match
       fallthrough) forces `Full` for all three containers;
     - phase 1 returns `may_mutate = ALL_TRUE` (Task 2.1 tightens).
     The binding decision and the `may_mutate` computation consume the SAME
     conservative facts (one walk, one set of observed surfaces).
  3. Add `#[cfg(test)] pub(crate) fn plan_for(script: &str) -> BindingPlan`:
     builds the base engine exactly like the mutating path, compiles at
     `OptimizationLevel::Simple`, returns `BindingPlan::compute`.
  4. This task is test-gated: the analyzer ships with its unit tests and is
     not yet referenced by production code (a `pub(crate)` item unused by
     the lib would fail `clippy -D warnings`), so production clippy for the
     crate runs at Task 1.2's checkpoint once the wiring lands. The module
     compiles under `cargo test -p camel-language-rhai --lib` from here on.
- Tests (`cargo test -p camel-language-rhai --lib binding_plan::` — NEW
  tests, expected compile/test failure before the task, pass after; the
  `plan_for` assertions below state the containers they name — every other
  container asserts `Skip` unless a rule forces `Full`):
  - `binding_plan_skips_an_unreferenced_container` — script
    `headers["h"] = 1;` → `headers == Full` (written), `properties == Skip`,
    `body == Skip`.
  - `binding_plan_prunes_to_literal_keys` — script
    `let x = properties.a; let y = properties["b"]; x + y` → `properties ==
    Pruned({"a","b"})` (the `+` operands are variables, not container
    chains).
  - `binding_plan_falls_back_on_dynamic_access` —
    `let k = "a"; let x = properties[k];` → `properties == Full`.
  - `binding_plan_falls_back_on_bare_container_use` — `let p = properties;`
    → `properties == Full`.
  - `binding_plan_falls_back_on_dot_write` — `properties.a = 1;` → `Full`.
  - `binding_plan_falls_back_on_index_write` — `properties["a"] += 1;` →
    `Full`.
  - `binding_plan_falls_back_when_a_chain_is_passed_to_a_call` —
    `let v = to_string(properties.a.b);` → `properties == Full`.
  - `binding_plan_falls_back_when_a_method_call_targets_the_container` —
    `let n = properties.keys().len();` → `properties == Full`.
  - `is_def_var_forces_full_on_every_container` —
    `let d = is_def_var("properties");` → ALL THREE containers `Full` (any
    call, any argument shape — the literal-name case included).
  - `is_def_var_computed_argument_forces_full` —
    `let n = "properties"; let d = is_def_var(n);` → all three `Full`.
  - `coerced_string_reader_keeps_containers_skip` —
    `["k"].map("property")` → ALL THREE containers `Skip` (no
    `Expr::Variable`, no binder, no `is_def_var`; the reader is
    JSON-backed and not a binding input). Twin with
    `["k"].some("has_property")` (`some` coerces its string argument to an
    FnPtr like `map` does; `index_of` does NOT coerce and is therefore not
    a dispatch test).
  - `binding_plan_visits_subscript_operators_as_own_chains` —
    `let x = properties.a[headers.k]; x` → `properties == Pruned({"a"})`,
    `headers == Pruned({"k"})`, `body == Skip` (the subscript operand is a
    separate chain; neither is a call argument).
  - `binding_plan_subscript_operand_visited_properties_full_headers_pruned` —
    `properties[headers.k]` → `properties == Full` (the first link is a
    dynamic subscript), `headers == Pruned({"k"})` (the bracket operand is
    re-visited as its own chain), `body == Skip`.
  - `binding_plan_nested_subscript_operand_forces_full` —
    `properties[headers[k2]]` → `properties == Full`, `headers == Full` (the
    operand's own first link is a dynamic subscript), `body == Skip`.
  - `binding_plan_subscript_suffix_chain_keeps_operand_pruned` —
    `properties[headers.k].a` → `properties == Full`,
    `headers == Pruned({"k"})` (the suffix link does not decompose the bracket
    operand), `body == Skip`.
  - `binding_plan_falls_back_on_operator_operand` —
    `let z = properties.a + 1; z` → `properties == Full` (the `+` is an
    `FnCall`; the chain is its argument).
  - `binding_plan_falls_back_on_let_rebinding` —
    `let properties = #{a: 1};` → `properties == Full`.
  - `binding_plan_falls_back_on_const_binder` — `const properties = 1;`
    (unused after) → `properties == Full`.
  - `binding_plan_falls_back_on_for_variable_binder` —
    `for properties in [1,2] { print("loop"); }` (retained body — an empty
    loop body optimizes to an empty AST) → `properties == Full`,
    `headers == Skip`, `body == Skip` (the binder arm, not the fallback).
  - `binding_plan_falls_back_on_for_counter_binder` —
    `for (x, properties) in "ab" { let y = x; }` (tuple destructure binds
    the element and the counter) → `properties == Full`, `headers == Skip`,
    `body == Skip`.
  - `binding_plan_falls_back_on_function_parameter_binder` —
    `fn f(headers) { headers }  f(1)` → `headers == Full`, `properties ==
    Skip`, `body == Skip`.
  - `binding_plan_falls_back_on_closure_parameter_binder` —
    `let f = |properties| 7;` (parameter unused — only the hoisted fn-def
    BINDER evidence can fire, not the unclassified fallthrough) →
    `properties == Full`, `headers == Skip`, `body == Skip`.
  - `binding_plan_falls_back_on_closure_capture` —
    `let f = || properties.a; f()` → `properties == Full`.
  - `binding_plan_falls_back_on_catch_binder` —
    `try { throw 1; } catch (properties) { }` → `properties == Full`,
    `headers == Skip`, `body == Skip` — the test REQUIRES the binder arm
    (`Stmt::TryCatch` must be individually matched by the walk); unrelated
    containers staying `Skip` is what distinguishes binder detection from
    the all-`Full` fallback, and it is part of the assertion.
  - `binding_plan_falls_back_on_unclassified_node` — `` `v=${properties.a}`
    `` → `properties == Full` (interpolated strings are the fallthrough
    anchor by design; amend the table and this test together).
  - `mutating_has_property_tests_containment_without_binding` —
    `let p = has_property("k");` → `properties == Skip` (presence readers
    neither add keys nor prevent Skip).
- Acceptance:
  - `cargo test -p camel-language-rhai --lib binding_plan` exits 0.
  - `cargo fmt --check --all` exits 0.
  - Production clippy is deferred to Task 1.2 (the module is not yet wired
    into the lib).
- [x] 1.1

### Task 1.2 — wire the plan AND the JSON-backed readers into the mutating path (atomic)

Phase 1 is atomic: Skip/Pruned application and the JSON-backed readers land
in the SAME production checkpoint. Applying Skip with the old snapshot
readers would break presence-only script steps (`lib.rs:1654-1678`): a
skipped container's presence reader must still answer from the pre-run JSON
map. Until this task's checkpoint, the analyzer of Task 1.1 is production-
unwired.

- Files:
  - `crates/languages/camel-language-rhai/src/binding_plan.rs` (modified:
    `ReaderView` + `impl`, see below)
  - `crates/languages/camel-language-rhai/src/lib.rs` (modified:
    `RhaiMutatingExpression` gains `plan`, `create_mutating_expression`
    computes it, `evaluate` clones it into `spawn_blocking`,
    `eval_mut_sync(ast, plan, limits, body, headers, properties)` applies
    it, new `register_mutating_readers`, `#[cfg(test)] pub(crate) fn
    eval_mut_sync_with_plan(ast, plan_override: Option<&BindingPlan>, …)`)
- Steps:
  1. Add `plan: BindingPlan` to `RhaiMutatingExpression`; compute from the
     cached exec AST in `create_mutating_expression`; thread through
     `evaluate` → `spawn_blocking` → `eval_mut_sync` (signature change
     updates ALL call sites, including the existing direct test callers at
     `lib.rs:6301`/`lib.rs:6357`).
  2. Per container in `eval_mut_sync`:
     - Ownership protocol: ONE owned clone of each pre-run JSON map per
       evaluation (the existing `evaluate` clones), wrapped in
       `Arc<HashMap<String, Value>>` and SHARED with the reader views. The
       `Full` pre rhai map is built once and held as `Arc<rhai::Map>` — the
       reader view and the diff borrow the SAME `Arc`; the scope is seeded
       via `working_copy` exactly once per bound container. After eval,
       drop the engine and views, then recover the owned JSON maps with
       `Arc::try_unwrap` (they are uniquely owned by then) — no deep copy of
       either representation.
     - `Skip`: omits the EAGER conversion entirely — no pre rhai map, no
       scope push, no `scope_map` borrow, no `map_deltas` (on-demand
       reader conversions still answer from the JSON map); commit base is
       the original owned map. For `body`: gate `body_change` outright (no
       `bind_body`, no marker, no stream counters, no `pre_body`) — the
       script cannot touch it.
     - `Pruned(keys)`: build the pre rhai map from exactly `keys`
       (`json_to_dynamic` with the existing target labels, absent keys
       omitted); push its working copy; after eval validate the bound scope
       map types first (both `headers` and `properties` `scope_map` calls
       happen before either diff, preserving `lib.rs:996-1014`), then run
       `map_deltas` over the pruned pre/post pair and commit deltas onto
       the recovered original map. A pruned key absent from the pre map but
       present post-eval is impossible by construction (writes force
       `Full`): return a payload-blind `LanguageError::ConversionError`
       naming the container (defensive arm).
     - `Full`: today's code path, byte-identical behavior.
     - Inbound conversion order stays HEADERS, PROPERTIES, BODY
       (`lib.rs:944-957`) for the containers each plan binds.
  3. `ReaderView` in `binding_plan.rs`:
     `pub(super) struct ReaderView { json: Arc<HashMap<String, Value>>,
     materialised: Arc<rhai::Map>, fallback: Mutex<HashMap<String,
     rhai::Dynamic>> }` with `pub(super) fn new(json, materialised)` and
     `pub(super) fn lookup(&self, key: &str, target: &str) ->
     Result<rhai::Dynamic, LanguageError>` — `lookup` is the single helper
     the registered readers and the memoization test both drive:
     `materialised` first (the value converted once at bind time), then the
     retained `fallback`, then convert from `json` on demand and RETAIN the
     conversion in `fallback` for the rest of the evaluation. An absent
     JSON key returns `Dynamic::UNIT`; a stored `null` converts to unit
     while `has_*` still answers `true` (pre-run containment). Retained
     values always come from the pre-run JSON, never from the post-write
     scope — presence and value readers are snapshot-backed, not live.
     ERROR DIRECTION: `lib.rs:377` `eval_error` maps Rhai errors to
     `LanguageError`, not the inverse — so the readers register with rhai's
     NATIVE fallible signature
     (`Result<Dynamic, Box<EvalAltResult>>`) and `lookup`'s `Err` arm (a
     converter failure, unreachable for `serde_json` values under the
     current JSON model) becomes a payload-blind internal
     `EvalAltResult::ErrorRuntime` path; state the choice in a code
     comment. Register the four readers on the mutating engine via
     `register_mutating_readers(engine, headers: Arc<ReaderView>,
     properties: Arc<ReaderView>)`: value readers return
     `view.lookup(...)`; `has_property`/`has_header` test containment on
     the `json` map (no conversion). Every container gets views registered
     regardless of plan: `Skip` → empty `materialised` with the real JSON
     map — value readers answer through the retained JSON fallback,
     presence readers from the JSON map), `Pruned` → pruned `materialised`,
     `Full` → full `materialised`.
  4. `may_mutate` is consumed by the write-back gate in phase 1 with
     `ALL_TRUE` (compare always runs) — the gate code lands here; Task 2.1
     only changes what `compute` returns.
  5. Write the runtime tests below. COUNTER RULE (every counter-assertion
     test in Tasks 1.2 and 2.1): `CONVERT_NODE_VISITS` and `diff_node_visits`
     are THREAD-LOCAL and `evaluate()` runs `eval_mut_sync` inside
     `spawn_blocking` — counter tests call `eval_mut_sync` /
     `eval_mut_sync_with_plan` DIRECTLY on the test thread (precedent:
     `outbound_counter_is_zero_today` lib.rs:6301,
     `diff_counter_counts_the_full_walk_today` lib.rs:6357) and assert the
     RETURNED transaction state `(Value, Option<Body>, headers, properties)`
     — the input exchange passed by clone is never inspected (it is
     untouched by construction; asserting it is vacuous). The async wrapper
     `evaluate()` is used by the oracle's computed leg only; the forced leg
     goes through `eval_mut_sync_with_plan(all_full())` and its output is
     materialized onto an input clone for comparison (`evaluate()` has no
     override hook). Counters are read only after successful evals. No test
     asserts wall time.
- Tests (NEW tests first fail; `cargo test -p camel-language-rhai --lib`):
  - `unreferenced_property_is_not_converted` — fixtures: empty headers,
    `Body::Empty`, `properties = {big: {k0..k5000: i64}, other: 1}` vs the
    same minus `big`; script `headers["h"] = 1; 7`; action: sync-eval both,
    `convert_node_visits()` deltas; assert: computed delta == 0 (empty
    headers, unbound body, `properties` Skip), the big/small deltas are
    EQUAL, `big` is bit-identical in the returned properties map; control:
    forced `properties = Full` delta > 0.
  - `pruned_property_map_converts_only_the_literal_keys` — fixture:
    `properties = {a: {x: 1, y: 2}, b: {x: 3, y: 4}, filler_{0..99}: i64}`;
    script `let s = [properties.a.x, properties["b"]["y"]]; s`; assert:
    computed delta == 6 (each `{x,y}` object: map node + two scalars),
    forced `Full` delta == 106 (plus the 100 filler scalars), returned
    properties == input properties.
  - `skipped_container_write_back_does_not_run` — fixture: empty headers,
    `Body::Empty`, `properties = {keep: "v"}`; script
    `headers["h"] = 1; 7`; assert: `diff_node_visits()` delta == 0, forced
    `properties = Full` control delta > 0, returned properties map identical
    to input.
  - `same_observable_result_planned_or_forced_full` — two scripts on a
    COMMON fixture `properties = {a: 1, kept: "old", b: 1}`: (i) read-only
    touch `let v = properties.a; headers["h"] = 1; v`; (ii) written
    `properties.b += 1; 7` (op-assign against the pre-existing `b`). Each:
    computed leg vs forced `all_full()` leg on twin owned-field clones;
    assert identical `(Value, Option<Body>, headers, properties)` triples,
    and for (ii) an expected outgoing properties map that retains
    `kept == "old"` with `b == 2`. Leg (i)'s computed plan is exercised once
    through the public async wrapper `evaluate()` as well, materializing
    its commit onto an input clone.
  - `computed_and_forced_full_agree_per_surface` — common fixture
    `properties = {a: 1, kept: "old", b: 1, k: "stored"}`; table of
    (script, expected outcome) rows — dot write `properties.b = 2;`,
    index write `properties["b"] = 2;`, op-assign `properties.b += 1;`
    (expected outgoing map retains `kept == "old"`, `b` updated),
    method-call receiver `let n = properties.keys().len(); n`, call
    argument `let s = to_string(properties.a); s`, `is_def_var` literal,
    `let properties = #{r: 1};` rebinding (outgoing properties == the
    replacement map), direct `call(Fn("property"), "k")` (result
    `"stored"`), method-form `Fn("property").call("k")` (result
    `"stored"`), free-call alias `let f = Fn("property"); call(f, "k")`
    (result `"stored"`), computed callback `let n = "property";
    ["k"].map(Fn(n))` (result `["stored"]`), escaping pointer
    `["k"].map(Fn("property"))` (result `["stored"]`) — the three
    reader-dispatch rows have computed plans of ALL THREE containers
    `Skip` (readers are not binding inputs), asserted explicitly so result
    equivalence cannot hide eager binding; each row: computed plan vs
    forced `all_full()` produce
    identical returned triples AND the row's asserted result/outcome
    (spec.md:117-127's per-surface outcome equivalence).
  - `two_key_read_matches_full_binding` — wide fixture
    `properties = {p0: 1, p5000: 4, filler_{1..4999}: i64}` (p1..p4999
    scalars); script `let x = properties.p0; let y = properties.p5000;
    [x, y]`; assert: returned Value == `[1, 4]`, computed and forced
    `all_full()` triples identical, body and headers unchanged, and the
    returned properties map equals the ORIGINAL input properties (not
    merely that the two legs agree).
  - `written_container_size_limit_matches_full_binding` — setup:
    `RhaiLimitsConfig { max_map_size: Some(4), ..default }`,
    `properties = {nested: {n1..n4: 1}}`, script `properties.b = 2; 7`;
    assert: the typed limit detail is exactly the contracted
    `max-map-size 4 exceeded` string, computed and forced-`Full` runs fail
    with that SAME error, and ROLLBACK is proven through the PUBLIC error
    path: one leg runs `evaluate()` on a real exchange and the exchange is
    bit-identical after the error (checking an input passed only by clone
    proves nothing).
  - `skipped_stream_body_stays_unbound` — `Body::Stream` fixture, script
    `headers["h"] = 1; 7` (never mentions body): eval succeeds, no refusal,
    returned body is `None` (original stream untouched).
  - `bound_stream_body_refusal_still_enforced` — same fixture, script
    `let x = body.len(); 7` (body referenced → `Full`): the existing
    stream-refusal rule still fires (positive control proving the Skip gate
    did not weaken the post-eval rule).
  - `has_only_skip_reads_json_containment` — `properties = {nullkey: null}`,
    `headers = {nullkey: null}`, both `Skip`; script
    `[has_property("absent"), has_property("nullkey"), has_header("absent"),
    has_header("nullkey")]`; assert `[false, true, false, true]` — both
    maps' presence readers answer from the pre-run JSON map while nothing
    is bound.
  - `pruned_container_mixed_presence_uses_json` — `properties = {a: 1,
    nullkey: null}`; script `let v = properties.a;
    [v, has_property("nullkey")]`; assert `[1, true]` — the non-materialised
    stored-null key is answered from JSON while `a` is materialised.
  - `reader_converts_only_the_requested_entry` — fixture:
    `properties = {k999: "v", filler_{0..998}: {x: 1, y: 2}}`; script
    `let v = property("k999"); v` (reader-only → the computed plan keeps
    `properties` on `Skip`); assert: computed delta == 1 (the scalar string
    entry converted from the JSON map through the retained fallback view),
    forced `Full` delta == 1 + 999·3 == 2998, and the computed delta does
    not grow when the filler count doubles (2000 fillers → still 1).
  - `reader_reachable_from_a_coerced_string_reads_a_skipped_container`
    (MANDATORY, AMENDMENT 4) — fixture: `properties = {k: 100}`; script
    `["k"].map("property")` (the only container access — no `Expr::Variable`,
    no binder, no `is_def_var`); action: `plan_for` the script AND sync-eval
    it; assert: the plan keeps ALL THREE containers `Skip`, the result is
    `[100]`, the returned properties map equals the input, and
    `convert_node_visits()` delta == 1 (one conversion answers the reader).
    Twin: `["k"].some("has_property")` keeps `Skip`, returns `true`
    (presence over the element, coerced like `map`), and equals a
    forced-`Full` run's result with delta 0 (containment converts
    nothing).
  - `reader_repeated_reads_convert_once_under_skip` — fixture: same
    `{k: <3-scalar object>}`; script `let a = ["k"].map("property");
    let b = ["k"].map("property"); [a, b]`; assert: BOTH reads return the
    stored object and `convert_node_visits()` delta == 4 exactly once for
    two reads (map node + three scalars, retained in the view).
  - `reader_fallback_conversion_is_retained` — direct `ReaderView::lookup`
    drive: json map entry `k` = object of 3 scalars, empty `materialised`;
    first `lookup` delta == 4 (map node + three scalars), second `lookup`
    delta == 0 and an equal value (retained).
  - `script_reader_sees_pre_run_snapshot` twin (lib test module; the
    existing `tests/read_only_surface.rs:137` mutating header test is left
    untouched) — `properties = {k0: 100}`; script
    `properties.k0 = 1; let old = property("k0");
    [old, has_property("k0"), has_property("absent")]`; assert result
    `[100, true, false]` (rhai array — tuples do not parse) and committed
    `k0 == 1`.
  - CANON COUNTER MIGRATIONS (existing-green regressions, adapted): the
    each-eval/repeated-eval convert-once pins (`lib.rs:6018-6138`) retain
    their all-`Full` leg AND add a computed-plan leg with EXACT counts: on
    the existing conversion fixture with body and headers skipped by the
    plan and the script `let v = properties.small.k1; v`, the computed leg
    asserts exactly `1 + FIXTURE_SMALL_PROP_KEYS` inbound nodes (the read
    key plus the small property's own nodes as the fixture defines them)
    and exactly 1 map working copy per evaluation, times five repetitions;
    `SNAPSHOT_WORKING_COPIES` shows skipped containers add no working copy;
    `diff_counter_counts_the_full_walk_today` gains the computed-plan leg
    (body unbound → N+1 visits) while its forced `all_full()` leg keeps the
    current N+2; `write_back_diff_never_evaluates_script_code` is
    unchanged (`DIFF_ENGINE_EVALS == 0` is plan-independent).
- Acceptance:
  - `cargo test -p camel-language-rhai` exits 0 (lib + integration + doc).
  - `cargo clippy -p camel-language-rhai --all-targets -- -D warnings`
    exits 0 (production wiring is complete at this checkpoint);
    `cargo fmt --check --all` exits 0; `cargo xtask lint-unwrap` exits 0.
  - The read-only surface (`create_expression`, `create_predicate`,
    `create_predicate_group`, `register_snapshot_readers`) is untouched and
    its tests pass unchanged.
  - Repo integration lane for the touched crate: `cargo test -p
    camel-language-rhai` (AGENTS.md COMPONENT LANES) — same command as the
    first gate.
- [x] 1.2

### Task 1.3 — docs: cost model proportional to reach

- Files:
  - `docs/src/languages/rhai.md` (modified)
- Steps:
  1. Rewrite `## Evaluation cost`: cost of a script step is proportional to
     what the script can reach — inbound conversion, scope binding, and the
     write-back diff (caller-side exchange field clones are unchanged);
     state the three binding inputs plainly: container variables — an
     unreferenced container is not converted, bound, or compared; literal-
     key reads on an unwritable container bind only those keys; every
     write, method call, call argument, dynamic first-link index, or
     iteration source on a container binds it in full; binders of a
     container name (`let`/`const`, loop variables and counters, function
     and closure parameters, captures) bind it in full; any `is_def_var`
     call binds every container in full; unknown shapes bind in full.
     Reader calls (`property`/`header`/`has_property`/`has_header`) are NOT
     binding inputs — literal, aliased, computed, or reached through
     rhai's string-to-FnPtr coercion, they read the pre-run state through
     retained on-demand conversions, so a reader-only script keeps its
     containers unbound; `has_property("k")` needs no binding at all.
  2. Replace the `### Measured cost` table (1.17/1.28/1.26 and
     6.06/6.22/6.95) with the persistent-exchange harness numbers (ms per
     evaluation, 5001 bound entries, one message one exchange,
     `loop: { count: R }`): no payload at all — v0.56 0.143, v0.57 0.177,
     v0.71 0.015; 5001-key map present, script never references
     `properties` — 0.158, 5.94, 1.71; one 5001-key map, read+write one
     key — v0.71 3.04; one 5001-element array untouched — 0.43; 5001
     separate properties, one touched — 3.52. Say what shape each row
     measures and that the old table measured in-script map construction
     per message.
  3. Keep the `Move the loop into the script` guidance and the limits
     subsection; add that a step whose script never touches the big buffer
     avoids the buffer's inbound conversion, scope binding, and write-back
     diff — the caller-side exchange field clones remain (the cost claim is
     scoped to conversion, binding, and diff).
  4. Do NOT insert the plan's own measured numbers — Task 2.2 adds them.
- Tests: `cd docs && mdbook build` exits 0.
- Acceptance: `cd docs && mdbook build` exits 0; no wall-time numbers in
  any `#[test]`; `cargo test -p camel-language-rhai` still green.
- [x] 1.3

## Phase 2: write-back skip, measurement

### Task 2.1 — may_mutate: skip the compare for provably unmutated containers

- Files:
  - `crates/languages/camel-language-rhai/src/binding_plan.rs` (modified:
    compute the real `ContainerFlags`)
  - `crates/languages/camel-language-rhai/src/lib.rs` (modified: consume
    per-container flags in the write-back gate wired in Task 1.2)
- Steps:
  1. Replace `ALL_TRUE` with the closed rule per container:
     `may_mutate = false` (compare skippable) only when the SAME conservative
     facts the binding decision consumed show NO binder of the container
     name (`Stmt::Var` let/const, both `Stmt::For` binds, fn/closure
     parameters, closure captures, `Stmt::Share`, catch binders), no
     assignment rooted at it, no method call on any chain rooted at it, no
     chain rooted at it passed to any call, no `for`-in source chain rooted
     at it, and no `is_def_var` call anywhere. Any of those — or
     any doubt — keeps `true`. A binder forces `true` for its container
     regardless of the binding choice (AMENDMENT 2). Reader calls cannot
     mutate and are not part of this rule (AMENDMENT 4); mutation-capable
     indirection is already covered by the call-argument clause.
  2. Consume the flags in the write-back: `Full`/`Pruned` with
     `may_mutate == false` borrows no `scope_map` and runs no `map_deltas`;
     the commit base stays the original map. The stream-refusal rule is NOT
     part of the compare: `counters.refuse_if_unforgiven` still runs for a
     bound body before any skip decision (the refusal is about reads, the
     compare is about writes). A `body` with `may_mutate == false` skips
     `body_change`'s value comparison only; a still-marker body stays
     unassigned.
  3. Write the tests below.
- Tests (`cargo test -p camel-language-rhai --lib`; sync direct calls per
  the COUNTER RULE; expected: the two `false`-side tests fail before, pass
  after):
  - `mutated_rebinding_keeps_compare` — `properties = {a: 1}`; script
    `let properties = #{replaced: 12}; 7`; assert: computed
    `may_mutate.properties == true`, eval succeeds, returned properties ==
    exactly the `#{replaced: 12}` map (the round-3 hole pinned as a
    regression test).
  - `unmutated_literal_read_skips_compare` — `properties = {a: 1}`; script
    `let v = properties.a; v`; action: same `Pruned` plan evaluated twice —
    once with the computed flags (`false`), once with flags forced to
    `ALL_TRUE` via the plan-override helper; assert: computed-leg
    `diff_node_visits()` delta == 0, all-true-leg delta == 1 (the single
    pruned-key comparison), returned properties identical in both.
  - `for_in_source_keeps_may_mutate` — `properties = {a: [1,2,3]}`; script
    `let s = 0; for e in properties.a { s += e; } s`; assert: computed
    `may_mutate.properties == true` (iteration aliases elements through
    shared handles).
- Acceptance:
  - `cargo test -p camel-language-rhai` exits 0 (full suite incl. phase 1).
  - `cargo clippy -p camel-language-rhai --all-targets -- -D warnings`
    exits 0; `cargo fmt --check --all` exits 0.
  - PRE-AUTHORIZED FALLBACK: if the proof cannot be closed with the rules
    above, keep `may_mutate == ALL_TRUE` constant, record the reason in the
    mission notes, flip the one `false`-expectation test
    (`unmutated_literal_read_skips_compare`) to expect the all-true
    behavior (delta == 1), and keep Task 2.2's measurement unchanged. Either
    landing is acceptable; an unrecorded decision is not.
- [x] 2.1

### Task 2.2 — harness measurement, acceptance classes, doc numbers

The owned-key bind micro-opt candidate is DROPPED by plan-bless round 1:
removing pruned entries from the pre-run JSON map breaks `has_*`
containment and the outgoing commit base (a consumed `Value` cannot be
reinserted into the original outgoing map, and the JSON view must stay
intact for the readers). Do NOT implement it without a new mission that
designs around the JSON view, the outgoing maps, the converter counters,
and the phase-1 ownership ceiling. Measurement is unaffected.

- Files:
  - `docs/src/languages/rhai.md` (modified: the plan's measured numbers
    appended under `### Measured cost`)
- Steps:
  1. Build the harness binary in the worktree with
     `CARGO_TARGET_DIR=/home/shared/tmp/rhai-binding-plan/target`:
     `cargo build -p camel-cli --release --no-default-features --features
     flavor-regular` (cold build ~25 min; poll in-turn; never detach).
     Copy to `/home/shared/tmp/rhai-ab/plan/camel`.
  2. Adapt LOCAL COPIES of the harness scripts (never the originals, never
     anything inside the repo; copies live under
     `/home/shared/tmp/rhai-binding-plan/var/`) so each class is a
     fixed-count loop with the specified script shape, no progress property
     and no predicate in A/B/C/C', comparing `plan/camel` against the
     v0.71 binary:
     - Driver: run each adapted script as
       `python3 /home/shared/tmp/rhai-binding-plan/var/<script>.py plan
       0.71.0` (the scripts take version DIRECTORY names under
       `/home/shared/tmp/rhai-ab/`, ANSI-stripped timestamps as today).
       Repetition counts: keep the existing loop defaults (R=4 for the
       small fixture, R=12 for the 5001-entry fixtures — BOTH loop counts
       run against the SAME 5001-entry payload so the difference cancels
       the buffer build); 3 successful
       samples per endpoint, at most 2 retries per endpoint on an invalid
       sample; a class that cannot produce 3 valid samples is reported
       FAILED with whatever samples it did collect (no median over fewer
       than three, no invented number) — never an unbounded wait, never a median of fewer than
       three.
     - A: `properties.buf` = 5001-key map; the loop script never mentions
       any container (literal-only body, e.g. `1 + 1`). Today 1.71, target
       ≤0.05 ms.
     - B: same fixture; loop script `let x = properties.buf["k0"]; x`
       (reads one key, writes nothing). Today 3.06, target ≤1.90 ms.
     - C: wide fixture `properties.p0..p5000`; read variant
       `let x = properties.p0; let y = properties.p5000; [x, y]`. Today
       3.52, target ≤0.06 ms.
     - C': same wide fixture; write variant
       `properties.p0 += 1; properties.p5000 += 1` — `Full` by design, NO
       target, measured and recorded.
     - D: `properties.buf` 5001-key nested map; loop script
       `let x = properties.buf["k0"]; properties.buf["k0"] = x + 1;` —
       today 3.31, target ≤3.40 ms (no regression). Identical script and
       loop on both binaries.
     - Normalization formula: `per_eval_ms = 1000 * (median_seconds_big −
       median_seconds_small) / (n_big − n_small)` with the loop counts
       above (n_big=12, n_small=4 at the 5001 fixtures); raw samples and
       both medians reported BEFORE the normalization.
     Keep the remaining `measure4.py`/`shapes.py`/`readpath.py` diagnostic
     modes where they still run; label the supplied baseline figures as
     historical if the rerun shapes differ from them (the old
     predicate-charged and filter-based modes are not comparable and are
     not copied into the matched comparison).
  3. Report every class with `n_small`, `n_big`, per-run medians, and the
     derived per-eval figure; append the measured table to
     `docs/src/languages/rhai.md` under `### Measured cost` (plan build vs
     v0.71 baseline, same shapes); carry every number into the mission park.
  4. Classes missing their target: park with the numbers and the diagnosis;
     do NOT redesign.
- Tests: none (measurement task; the wall-time prohibition is absolute).
- Acceptance:
  - All five classes reported with raw medians in the mission notes and the
    park; the doc table added.
  - `cd docs && mdbook build` exits 0.
- [x] 2.2

## Phase exits

- Phase 1 exit: `openspec validate rhai-binding-plan --type change --json`
  clean; `cargo test -p camel-language-rhai` green (the crate's AGENTS.md
  integration lane); `cargo fmt --check --all` and the AGENTS.md clippy
  registry legs for the touched crate green; inter-phase review
  (`@reviewers/r_glm`) between phases.
- Phase 2 exit: same gates + the measured classes recorded.
- The mission PARKS at the merge gate: no merge, no push, no tag, bd
  rc-nw8ly stays open.
