# Tasks: on-exceptions-to-error

Single-phase change (design.md has no `## Phases` section). Spec blessed at
round 2 (BLESS-WITH-FIXES, all-mechanical fixes applied, gate closed per
e_opus ruling 2026-12-18). Blessed hash
sha256:dd19e7421e0cda2705772a59e32329b863259a89ae3f9872970e5786ed72621d.

## camel-dsl

### Task 1.1: Reject a `to:` clause step at load + rejection tests

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)
- `crates/camel-dsl/tests/on_exceptions_inline_to_rejection_test.rs` (new)

**Steps:**
1. Create `crates/camel-dsl/tests/on_exceptions_inline_to_rejection_test.rs`
   FIRST (tests before production edits). Imports:
   `camel_api::{CamelError, ConfigValidationError}`,
   `camel_dsl::{compile_declarative_route, parse_json_to_declarative,
   parse_yaml_to_declarative}`. Helpers, shaped after
   `transacted_load_rejections.rs`:
   - `fn yaml_route_error(yaml: &str) -> String` —
     `parse_yaml_to_declarative(yaml)` (expect 1 route), call
     `compile_declarative_route`, panic on `Ok`, match
     `Err(CamelError::RouteError(m))` and return `m`, panic on any other
     variant.
   - `fn json_route_error(json: &str) -> String` — same via
     `parse_json_to_declarative`.
   - `fn expect_ok(yaml: &str)` — same parse+compile path, panic on `Err`.
   Route fixture skeleton (YAML):
   ```yaml
   routes:
     - id: on-exceptions-to
       from: direct:start
       error_handler:
         on_exceptions:
           - kind: "*"
             handled: true
             steps:
               - to: "direct:cleanup"
   ```
   (adjust the clause fields per test; JSON equivalent:
   `{"routes":[{"id":"on-exceptions-to","from":"direct:start",
   "error_handler":{"on_exceptions":[{"kind":"*","handled":true,
   "steps":[{"to":"direct:cleanup"}]}]}}]}`)
2. Write the six Task 1.1 tests (spec below), then run the RED phase:
   `cargo test -p camel-dsl --test on_exceptions_inline_to_rejection_test`.
   Red-state contract (all four must hold before any compile.rs edit):
   - Tests 1, 2, 3 FAIL by reaching the OLD generic error (message contains
     `no executable steps remain`).
   - Test 6 FAILS by returning `Ok` (the mixed clause loads today).
   - Tests 4 and 5 PASS (precedence guards — the typed conflict and the
     transacted rejection exist today).
   Parse or build failures do NOT count as red — fix the fixture/test code
   until the contract above holds.
3. In `crates/camel-dsl/src/compile.rs`, immediately after
   `lowered_steps_contain_transacted` (~line 1215), add:
   ```rust
   /// Whether any step in `steps` is a destination `to:` hop, at any depth.
   ///
   /// `BuilderStep::To` is an endpoint-URI routing step: it cannot be
   /// composed into the inline exception pipeline (rc-bh0ct). Mirrors
   /// `lowered_steps_contain_transacted`: the container enumeration lives in
   /// [`lowered_child_steps`], recursion at any depth.
   fn lowered_steps_contain_to(steps: &[BuilderStep]) -> bool {
       steps.iter().any(|step| {
           matches!(step, BuilderStep::To(_))
               || lowered_child_steps(step)
                   .iter()
                   .any(|child| lowered_steps_contain_to(child))
       })
   }
   ```
4. In the `on_exceptions` clause-steps block, immediately AFTER the existing
   `lowered_steps_contain_transacted` rejection arm (compile.rs:1109-1115)
   and BEFORE `let total = compiled_steps.len();` (compile.rs:1116), add:
   ```rust
   if lowered_steps_contain_to(&compiled_steps) {
       return Err(CamelError::RouteError(
           "error_handler.on_exceptions: a `to:` step is not supported inline \
            — use handled_by instead"
               .into(),
       ));
   }
   ```
   This placement is load-bearing. Precedence chain, in order: typed layout
   conflict (`OnExceptionStepsHandledByConflict`, compile.rs:2916-2937) →
   clause-step lowering → transacted rejection (compile.rs:1109-1115) →
   `to:` rejection (this arm) → unsupported-step filter (compile.rs:
   1122-1138) → filtered warn (1141-1148) → generic `handled=true` error
   (1149-1156).
5. Rerun `cargo test -p camel-dsl --test
   on_exceptions_inline_to_rejection_test`: GREEN phase, all six pass.

**Tests:** (each: setup → action → assert; all through the production
entries `compile_declarative_route` / `parse_yaml_to_declarative` /
`parse_json_to_declarative`)
- `yaml_clause_to_step_handled_true_rejected`: YAML route, clause
  `{kind: "*", handled: true, steps: [{to: "direct:cleanup"}]}` → compile →
  `yaml_route_error` message contains `error_handler.on_exceptions`,
  `` `to:` ``, `handled_by`; does NOT contain `no executable steps remain`.
- `json_clause_to_step_rejected`: JSON route with the same clause shape →
  `json_route_error` message contains the same three substrings.
- `nested_to_inside_filter_rejected`: clause steps
  `[{filter: {simple: "${body} != null", steps: [{to: "direct:cleanup"}]}}]`,
  `handled: true` → error message contains `error_handler.on_exceptions`,
  `` `to:` ``, `handled_by`.
- `transacted_block_containing_to_keeps_transacted_error`: use the skeleton
  fixture verbatim except replace the clause fields with exactly the cited
  fixture's (no `kind`, no `handled`; `message_contains: "boom"`, steps
  `[{transacted: {datasource: pg, steps: [{to: "sql:select 1?datasource=pg"}]}}]`)
  (`transacted_load_rejections.rs:305-317` shape) → error message
  contains `transacted block`, `error_handler.on_exceptions`, `handled_by`
  — the `transacted block` substring proves the to-scan did not fire.
- `steps_handled_by_conflict_keeps_precedence`: clause with
  `handled_by: "direct:shaper"` AND `steps: [{to: "direct:cleanup"}]` →
  compile returns
  `Err(CamelError::ConfigValidation(ConfigValidationError::OnExceptionStepsHandledByConflict))`
  (match the typed variant, panic on anything else).
- `mixed_executable_unsupported_to_steps_handled_unset_rejected`: clause,
  NO `handled`/`continued`, steps
  `[{log: {message: {value: "checkpoint"}}}, {set_body: {value: "x"}},
  {to: "direct:cleanup"}]` → `yaml_route_error` message contains
  `error_handler.on_exceptions`, `` `to:` ``, `handled_by`. This clause
  warns and loads before the change, so this failure is reachable only if
  the to-scan precedes the unsupported-step filter (delta scenario
  order-pin; no log capture, per Q2 option b). NOTE the log fixture form:
  `{message: {value: "checkpoint"}}` — a bare-string `message` lowers to a
  Simple expression (`yaml.rs:1099-1107`) and the filter would drop it as
  `DeclarativeLog`, defeating the mixed-branch intent; `{value: ...}`
  without `${` lowers to `Literal` and stays an executable `Classified`
  step (`yaml.rs` `bare_string_value_source`).

Expected before the implementation exists: tests 1, 2, 3 and 6 FAIL (they
return Ok or a different error); tests 4 and 5 are unchanged-behaviour
precedence guards that PASS before AND after — do not "fix" them if they
are green in the red phase. After the change: all six pass.

**Acceptance:**
- `cargo test -p camel-dsl --test on_exceptions_inline_to_rejection_test`
  exits 0 with all six tests passing.
- `cargo test -p camel-dsl --test transacted_load_rejections --test
  transacted_load_wiring_test --test on_exceptions_retry_inherit_test --test
  on_exception_code_tests` exits 0 (existing on_exceptions/transacted
  surface unchanged).
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.

- [x] 1.1

### Task 1.2: Preserved-behaviour regression tests

**Files:**
- `crates/camel-dsl/tests/on_exceptions_inline_to_rejection_test.rs`
  (modified — append tests; reuse the Task 1.1 helpers)

**Steps:**
1. Append the three tests below to the Task 1.1 test file. No production
   code changes in this task.

**Tests:** (each: setup → action → assert)
- `unsupported_plus_executable_without_to_loads`: clause,
  `handled: true`, steps
  `[{log: {message: {value: "checkpoint"}}}, {set_body: {value: "x"}}]` →
  compile succeeds (`expect_ok`). `handled: true` makes load success
  meaningful: if no executable step survived, the generic error would fire,
  so `Ok` proves an executable step remained. The filtered warn is NOT
  asserted (Q2 option b: order is pinned by rejection outcome only).
- `unsupported_only_handled_true_generic_error`: clause,
  `handled: true`, steps `[{set_body: {value: "x"}}]` → `yaml_route_error`
  message contains `no executable steps remain` and does NOT contain
  `` `to:` ``.
- `all_executable_clause_loads`: clause, `handled: true`, steps
  `[{log: {message: {value: "checkpoint"}}}]` → compile succeeds
  (`expect_ok`) — an all-executable clause neither warns nor errors (load
  outcome pinned). Same `{value: ...}` fixture form as above.

Expected: these three pass BEFORE and AFTER Task 1.1's change (regression
guards for the preserved-behaviour branches; they pin the delta's
preserved-pair scenarios and the all-executable normative claim).

**Acceptance:**
- `cargo test -p camel-dsl --test on_exceptions_inline_to_rejection_test`
  exits 0 (all nine tests).
- `cargo test -p camel-dsl` exits 0 (full crate suite, lanes included).

- [x] 1.2

## docs

### Task 2.1: Document the clause `to:` load error in the error-handling guide

**Files:**
- `docs/src/concepts/error-handling.md` (modified)

**Steps:**
1. In the `on_exceptions` clause section's load-error list (~lines 201-207,
   the block that begins "Two layouts are load errors:"): change the lead-in
   to "Three layouts are load errors:" and append a third bullet in the same
   style as the existing two:
   - a `to:` step inside a clause's inline `steps` (including nested inside
     another step) is a load error that names the step and points at
     `handled_by`. Route the exchange to another endpoint with the
     clause-level `handled_by` field instead.
2. Change nothing else in the file. English prose per the language policy.

**Tests:**
- No executable tests (prose-only change; the acceptance below is the
  machine check).

**Acceptance:**
- Task start preconditions: record the pre-task revision
  (`git -C <worktree> rev-parse HEAD`); the worktree must be CLEAN at task
  start (`git -C <worktree> status --short` empty — prior tasks are
  committed before this task dispatches).
- After the edit, `git -C <worktree> status --short` — the WHOLE worktree,
  tracked AND untracked — lists EXACTLY ` M
  docs/src/concepts/error-handling.md` and nothing else. No edits to
  `.opencode/*`, `.github/*`, `flake.nix`, ADRs, or any other file.
- `grep -n "Three layouts are load errors" docs/src/concepts/error-handling.md`
  finds the updated lead-in, and the new bullet beneath it names `to:` and
  `handled_by` (grep the bullet's `to:` text — `handled_by` alone already
  appears elsewhere in the guide).

- [x] 2.1
