# Tasks: empty-body-text-conversion

## camel-test (end-to-end, red first)

### Task 1.1: End-to-end empty-body test, verified red on unfixed source

**Files:**
- `crates/camel-test/tests/convert_body_empty_body_e2e_test.rs` (new)

**Steps:**
1. Create the test file. Fixture pattern from
   `crates/camel-test/tests/bean_integration_test.rs` (`create_test_controller_with_registry`
   at line ~105) PLUS component registration, because an empty `Registry`
   cannot resolve `to:` sinks at compile time (`resolve_component` reads the
   registry only; precedent: bean_integration_test.rs:352-358 registers
   `MockComponent` for exactly this reason). Concretely:
   `use camel_api::{Body, CamelError, Exchange, Message};`,
   `use camel_bean::BeanRegistry;`,
   `use camel_component_log::LogComponent;`,
   `use camel_core::{DefaultRouteController, Registry};`,
   `use camel_dsl::{compile_declarative_route, parse_yaml_to_declarative};`,
   `use std::sync::{Arc, Mutex as StdMutex};`, `use tower::ServiceExt;`.
   Build: `let mut registry = Registry::new();
   registry.register(Arc::new(LogComponent::new()));` (match the exact
   `register` signature used at bean_integration_test.rs:352-358), then
   `DefaultRouteController::with_beans(Arc::new(StdMutex::new(registry)),
   Arc::new(StdMutex::new(BeanRegistry::new())))`.
   Note `parse_yaml_to_declarative` returns `Vec<DeclarativeRoute>` (see
   `camel-dsl/src/yaml.rs` and its use in
   `camel-test/tests/route_example_parser_sweep.rs`) —
   `compile_declarative_route` takes the route by value, so use
   `routes.remove(0)` (no `use camel_dsl::model::DeclarativeRoute` needed).
2. Write test `convert_body_to_text_over_empty_body_completes`: YAML
   document with the `routes:` root (required by `parse_yaml_to_declarative`),
   route `- id: "empty-convert-text"`, `from: "direct:start"`, steps
   `- convert_body_to: "text"` then `- to: "log:e2e"`; parse with
   `parse_yaml_to_declarative`, take the first route, compile with
   `compile_declarative_route`, then
   `controller.compile_route_definition(route_def).unwrap()`.
3. In the same test, build `Exchange::new(Message::new(Body::Empty))`,
   `pipeline.oneshot(exchange).await.unwrap()`, and assert
   `matches!(&result.input.body, Body::Text(s) if s.is_empty())`.
4. Write three strict/sibling tests on the same harness:
   - `convert_body_to_json_over_empty_body_stays_strict`: steps
     `- convert_body_to: "json"` → `- to: "log:e2e"`, input `Body::Empty`;
     assert `oneshot` returns `Err(CamelError::TypeConversionFailed(_))`.
   - `convert_body_to_xml_over_empty_body_stays_strict`: same with
     `convert_body_to: "xml"`; same Err assertion.
   - `convert_body_to_bytes_over_empty_body_completes`: same as the text
     test but `- convert_body_to: "bytes"`; assert
     `matches!(&result.input.body, Body::Bytes(b) if b.is_empty())`.
5. Run the test file against the UNFIXED source (the worktree base before
   Task 2.1 lands): `cargo test -p camel-test --test convert_body_empty_body_e2e_test`.
6. Record the exact failure text of
   `convert_body_to_text_over_empty_body_completes` (expected shape: panic or
   unwrap on `cannot convert Empty body to Text` / `body coercion failed` —
   NOT a `ComponentNotFound` compile panic; if you see `ComponentNotFound`
   or any compile error, fix the fixture first and re-record) in a header
   comment `//! RED on main 4d729c8be: <failure line>` at the top of the
   test file, and in the task report. Standalone outcome on unfixed source
   must be exactly: 2 failed (`convert_body_to_text_over_empty_body_completes`
   with `cannot convert Empty body to Text`,
   `convert_body_to_bytes_over_empty_body_completes` with
   `cannot convert Empty body to Bytes`), 2 passed (the json and xml strict
   tests). Record both red failure texts. If the standalone outcome differs
   from this exact shape, STOP and report
   `test-design-gap: <observed outcome>` instead of adjusting assertions.

**Tests:**
- `convert_body_to_text_over_empty_body_completes`: registry pre-seeded with
  `LogComponent`; YAML route `convert_body_to: text` → `to: log:e2e`;
  exchange with `Body::Empty` → `pipeline.oneshot` → route completes and
  `result.input.body` matches `Body::Text(s)` with `s.is_empty()`.
  Expected on unfixed source: FAIL (red) with
  `cannot convert Empty body to Text`; expected after Task 2.1: PASS.
  Command: `cargo test -p camel-test --test convert_body_empty_body_e2e_test convert_body_to_text_over_empty_body_completes`.
- `convert_body_to_bytes_over_empty_body_completes`: same harness, target
  `bytes` → completes, `result.input.body` matches `Body::Bytes(b)` with
  `b.is_empty()`. Expected on unfixed source: FAIL (red); after Task 2.1: PASS.
  Command: `cargo test -p camel-test --test convert_body_empty_body_e2e_test convert_body_to_bytes_over_empty_body_completes`.
- `convert_body_to_json_over_empty_body_stays_strict`: same harness, target
  `json` → `oneshot` returns `Err(CamelError::TypeConversionFailed(_))`.
  Expected: PASS both before and after Task 2.1.
  Command: `cargo test -p camel-test --test convert_body_empty_body_e2e_test convert_body_to_json_over_empty_body_stays_strict`.
- `convert_body_to_xml_over_empty_body_stays_strict`: same harness, target
  `xml` → same Err assertion. Expected: PASS both before and after Task 2.1.
  Command: `cargo test -p camel-test --test convert_body_empty_body_e2e_test convert_body_to_xml_over_empty_body_stays_strict`.

**Acceptance:**
- Red evidence recorded: standalone run on unfixed source shows exactly
  2 failed (text + bytes, with the conversion-failure texts) and 2 passed
  (json + xml strict); the red failure texts are pasted in the file header
  comment and the task report.
- `cargo test -p camel-test --test convert_body_empty_body_e2e_test` exits 0
  after this task only if run together with the Task 2.1 fix; standalone at
  this point the text test is expected to fail (that is the deliverable).
- No new `unwrap()` outside tests, `cargo fmt --check` clean on the new file.

- [x] 1.1

## camel-api + camel-core + camel-processor (fix + unit tests)

### Task 2.1: Totality arms in the converter and unit-test contract updates

**Files:**
- `crates/camel-api/src/body_converter.rs` (modified)
- `crates/camel-core/src/lifecycle/adapters/body_coercing.rs` (modified, tests only)
- `crates/camel-processor/src/convert_body.rs` (modified, tests only)

**Steps:**
1. In `crates/camel-api/src/body_converter.rs`, replace the
   `(Body::Empty, BodyType::Text)` arm body with
   `Ok(Body::Text(String::new()))` and the `(Body::Empty, BodyType::Bytes)`
   arm body with `Ok(Body::Bytes(Bytes::new()))`. Do NOT touch the
   `(Body::Empty, BodyType::Json)` / `(Body::Empty, BodyType::Xml)` arms,
   the `Stream` arm, or any other arm.
2. In the `#[cfg(test)] mod tests` of the same file: rename the existing
   `empty_to_text_fails` test (~line 250) to `empty_converts_to_empty_text`
   and flip it to assert the new totality (`Ok(Body::Text(s))` with
   `s.is_empty()`); add `empty_converts_to_empty_bytes` asserting
   `convert(Body::Empty, BodyType::Bytes)` → `Ok(Body::Bytes(b))` with
   `b.is_empty()`; add `empty_to_json_still_errors` asserting
   `Err(CamelError::TypeConversionFailed(ref msg))` with
   `msg.contains("Json")`; rename `test_empty_to_xml_fails` (~line 406) to
   `empty_to_xml_still_errors` and strengthen it to assert
   `msg.contains("Xml")` on the error message.
3. In `crates/camel-core/src/lifecycle/adapters/body_coercing.rs`, rewrite
   `empty_to_text_fails_with_coercion_error` (line ~127) into
   `empty_to_json_fails_with_coercion_error`: `BodyCoercingProcessor::new`
   with `BodyType::Json`, exchange with `Body::Empty`, assert
   `Err(CamelError::TypeConversionFailed(ref msg))` with
   `msg.contains("body coercion failed")`; and add
   `empty_to_text_coerces_to_empty_string`: contract `BodyType::Text`,
   `Body::Empty` → `Ok(Body::Text(s))` with `s.is_empty()`.
4. In `crates/camel-processor/src/convert_body.rs`, rewrite
   `invalid_conversion_returns_err` (line ~89): keep the name, switch the
   target to `BodyType::Json` so it asserts the strict pair
   (`Body::Empty` → `Err(TypeConversionFailed(_))`); add
   `empty_to_text_yields_empty_text`: `ConvertBodyTo::new(IdentityProcessor,
   BodyType::Text)` with `Body::Empty` → `Ok` and
   `result.input.body == Body::Text(String::new())`; add
   `empty_to_bytes_yields_empty_bytes` analogously.
5. Run `cargo fmt --check` and `cargo clippy -p camel-api -p camel-core -p
   camel-processor -- -D warnings` on the touched crates; fix findings.

**Tests:**
- `empty_converts_to_empty_text` (camel-api): `convert(Body::Empty,
  BodyType::Text)` → `Ok(Body::Text(s))`, `s.is_empty()`. Command:
  `cargo test -p camel-api --lib body_converter`.
- `empty_converts_to_empty_bytes` (camel-api): `convert(Body::Empty,
  BodyType::Bytes)` → `Ok(Body::Bytes(b))`, `b.is_empty()`. Command: same.
- `empty_to_json_still_errors` / `empty_to_xml_still_errors` (camel-api):
  strict pairs return `Err(TypeConversionFailed)` mentioning `Json`/`Xml`.
  Command: same.
- `empty_to_json_fails_with_coercion_error` (camel-core): strict pair under
  `BodyCoercingProcessor` errors with "body coercion failed". Command:
  `cargo test -p camel-core --lib body_coercing`.
- `empty_to_text_coerces_to_empty_string` (camel-core): Text contract over
  `Body::Empty` → `Ok(Body::Text(""))`. Command: same.
- `invalid_conversion_returns_err` (camel-processor, rewritten): Empty→Json
  via `ConvertBodyTo` errors. `empty_to_text_yields_empty_text` /
  `empty_to_bytes_yields_empty_bytes` (camel-processor): Empty→Text/Bytes via
  the step service succeed with empty payloads. Command:
  `cargo test -p camel-processor --lib convert_body`.

**Acceptance:**
- `cargo test -p camel-api --lib` exits 0.
- `cargo test -p camel-core --lib` exits 0.
- `cargo test -p camel-processor --lib` exits 0.
- `cargo clippy -p camel-api -p camel-core -p camel-processor -- -D warnings`
  exits 0; `cargo fmt --check --all` exits 0.
- The diff touches ONLY the three listed files and only the arms/tests named.

- [x] 2.1

## camel-test (green) + gate sweep

### Task 3.1: End-to-end green and crate gates

**Files:**
- none (verification task; no source edits — if an edit is needed, STOP and
  report `test-design-gap: <what>`)

**Steps:**
1. Run `cargo test -p camel-test --test convert_body_empty_body_e2e_test` —
   all four tests must pass now (Task 2.1 landed). This is the red→green
   proof: pair the recorded red text from Task 1.1 with this green exit.
2. Run the touched-crate gates: `cargo test -p camel-api`,
   `cargo test -p camel-dsl`, `cargo test -p camel-core --lib`,
   `cargo test -p camel-processor`, `cargo test -p camel-component-http`.
   Record exit codes.
3. Run `cargo test -p camel-test --features integration-tests --no-run`
   (camel-test lane compile of its whole integration surface, including the
   new test file).
   Note: the binding gate authority remains `bash scripts/gates-local.sh`,
   run by the conductor before park; this task's list is the per-task
   pre-check, not the sweep.

**Tests:**
- `convert_body_to_text_over_empty_body_completes` (from Task 1.1): now
  passes. Command: `cargo test -p camel-test --test convert_body_empty_body_e2e_test`.
- Full touched-crate suites listed in Steps 2–3, exit 0 each.

**Acceptance:**
- e2e suite green (exit 0) with the Task 1.1 red text on record.
- All Step 2–3 commands exit 0.
- No source file modified by this task (`git status --short` shows no diff
  beyond the test file from Task 1.1 and the Task 2.1 files).

- [x] 3.1
