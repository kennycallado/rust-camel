# Tasks: language-error-classes

Single-phase change (mission 797, bd rc-fukc6). Blessed design:
`design.md` (audit + test matrix #1-#10). Spec delta:
`specs/language-value-boundary/spec.md` (MODIFIED "Evaluation errors carry
typed diagnostics"). The three new delta scenarios are owned by: jsonpath
size→limit → Task 1; jsonpath coercion→conversion (Body::Empty) → Task 1;
minijinja timeout→timeout (both paths) → Task 2. Pre-existing xpath
scenarios in the same requirement keep their existing coverage in
`camel-language-xpath` tests — untouched by this change.

Environment: `CARGO_TARGET_DIR=/home/shared/tmp/language-error-classes/target`,
`TMPDIR=/home/shared/tmp`, work in the worktree only, never in main.

## Task 1.1: jsonpath structured error classes

**Files:**
- `crates/languages/camel-language-jsonpath/src/lib.rs` (modified)

**Steps:**
1. In `extract_json`, replace the `Body::Text` oversized-input return
   (current `LanguageError::EvalError(format!("input size {} bytes exceeds
   limit of {limit} bytes", s.len()))`, ~line 155) with
   `LanguageError::EvalFailure { class: ExpressionErrorClass::Limit,
   position: None, detail: Some("input exceeds maximum allowed
   size".to_string()) }` — exact xpath text
   (`camel-language-xpath/src/lib.rs:238-240`), no size numbers.
2. Replace the other-body coercion failure `map_err` (~line 174) with
   `LanguageError::EvalFailure { class: ExpressionErrorClass::Conversion,
   position: None, detail: Some("body is not JSON and cannot be
   coerced".to_string()) }`; the closure must ignore the converter error
   (`|_|`) — the `{e}` embed is removed.
3. Extract the `.and_then(|b| match b { ... })` coercion tail into a private
   helper `fn coerced_body_json(b: Body, max_depth: usize) ->
   Result<JsonValue, LanguageError>`: `Body::Json(v)` arm runs
   `check_depth(&v, max_depth)?` then `Ok(v)`; any other body returns
   `LanguageError::EvalFailure { class: ExpressionErrorClass::Conversion,
   position: None, detail: Some("body coercion did not produce
   JSON".to_string()) }`. Call it from `extract_json`'s other-body arm.
4. Add private helper `fn map_query_error(_e: jsonpath_rust::parser::errors::
   JsonPathError) -> LanguageError` returning `LanguageError::EvalFailure {
   class: ExpressionErrorClass::Runtime, position: None, detail:
   Some("jsonpath query evaluation failed".to_string()) }` and change
   `run_query_all` to `.map_err(map_query_error)` — query text and engine
   Display are dropped.
5. Replace test `oversized_input_is_rejected` with
   `oversized_text_body_maps_to_limit_class` (same arrange: config
   `max_input_bytes: Some(100)`, 200-byte JSON text body; act: `evaluate`;
   assert: bind the error and `match &err` on
   `LanguageError::EvalFailure { class: ExpressionErrorClass::Limit,
   position: None, detail: Some(d) }` with `assert_eq!(d, "input exceeds
   maximum allowed size")`, then pin the FULL redacted Display:
   `assert_eq!(err.to_string(), "evaluation failure: limit: input exceeds
   maximum allowed size")` — this exact-Display assertion pins the ban on
   byte counts and body fragments (no `contains("bytes")` half-measure).
6. Add test `non_coercible_body_maps_to_conversion_class`: exchange with
   `Body::Empty`; `evaluate("$.key")`; assert
   `EvalFailure { Conversion, None, Some(d) }` with
   `assert_eq!(d, "body is not JSON and cannot be coerced")`; assert
   `!err.to_string().contains("cannot convert Empty body")` (no converter
   text).
7. Add test `coerced_non_json_body_maps_to_conversion_class`: call
   `coerced_body_json(Body::Text("x".to_string()), 64)` directly (defensive
   arm); assert `EvalFailure { Conversion, None, Some(d) }` with
   `assert_eq!(d, "body coercion did not produce JSON")`.
8. Add test `query_engine_error_maps_to_runtime_static`: call
   `map_query_error(jsonpath_rust::parser::errors::JsonPathError::
   UnexpectedPestOutput)` (constructible unit variant; injected provider
   error); assert `EvalFailure { Runtime, None, Some(d) }` with
   `assert_eq!(d, "jsonpath query evaluation failed")`.

**Tests:** (executable specs)
- `oversized_text_body_maps_to_limit_class` — setup: `JsonPathLanguage::
  with_config(JsonPathConfig { max_input_bytes: Some(100),
  ..Default::default() })`, expression `$.key`, exchange with 200-byte
  `Body::Text` → action: `expr.evaluate(&ex).await` → assert: `match &err`
  exact `EvalFailure { Limit, None, Some("input exceeds maximum allowed
  size") }` AND exact Display `assert_eq!(err.to_string(), "evaluation
  failure: limit: input exceeds maximum allowed size")` → command:
  `cargo test -p camel-language-jsonpath
  oversized_text_body_maps_to_limit_class` → expected: FAILS before step 1
  (legacy EvalError), PASSES after.
- `non_coercible_body_maps_to_conversion_class` — setup: default language,
  exchange `body = Body::Empty` → action: `evaluate` → assert: exact
  `EvalFailure { Conversion, None, Some("body is not JSON and cannot be
  coerced") }`, no converter text → command: `cargo test -p
  camel-language-jsonpath non_coercible_body_maps_to_conversion_class` →
  expected: FAILS before step 2, PASSES after.
- `coerced_non_json_body_maps_to_conversion_class` — setup: none (direct
  helper call) → action: `coerced_body_json(Body::Text("x".into()), 64)` →
  assert: exact `EvalFailure { Conversion, None, Some("body coercion did
  not produce JSON") }` → command: `cargo test -p camel-language-jsonpath
  coerced_non_json_body_maps_to_conversion_class` → expected: FAILS before
  step 3 (symbol absent), PASSES after.
- `query_engine_error_maps_to_runtime_static` — setup: none (direct helper
  call with synthetic `JsonPathError::UnexpectedPestOutput`) → action:
  `map_query_error(...)` → assert: exact `EvalFailure { Runtime, None,
  Some("jsonpath query evaluation failed") }` → command: `cargo test -p
  camel-language-jsonpath query_engine_error_maps_to_runtime_static` →
  expected: FAILS before step 4, PASSES after.
- Existing `jsonpath_invalid_body_error_is_conversion_class_no_snippet`
  must stay green unchanged (invalid-JSON Conversion pin).

**Acceptance:**
- `cargo test -p camel-language-jsonpath` exits 0; report the per-target
  `test result:` counts (before: 31 lib tests; expected after: 34).
- `cargo clippy -p camel-language-jsonpath --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check -p camel-language-jsonpath` exits 0 (run
  `cargo fmt` on the file first if needed).
- `grep -n "format!" crates/languages/camel-language-jsonpath/src/lib.rs`
  shows no `format!` remaining in any error-mapping arm changed by steps
  1/2/4 (`check_depth`'s legacy depth message stays by design).

- [x] 1.1

## Task 1.2: minijinja structured error classes

**Files:**
- `crates/languages/camel-language-minijinja/src/engine.rs` (modified)

**Steps:**
1. Replace the `evaluate` timeout arm (~line 351: `Err(_) => return
   Err(LanguageError::EvalError("minijinja execution timeout".to_string()))`)
   with `return Err(timeout_failure())`, adding the private helper
   `fn timeout_failure() -> LanguageError { LanguageError::EvalFailure {
   class: ExpressionErrorClass::Timeout, position: None, detail:
   Some("minijinja execution timeout".to_string()) } }`.
2. Replace the `render` timeout arm (~line 607) with the same
   `timeout_failure()` call.
3. Add private helper `fn join_failure_error() -> LanguageError {
   LanguageError::EvalFailure { class: ExpressionErrorClass::Runtime,
   position: None, detail: Some("minijinja render task failed".to_string())
   } }`; replace BOTH join arms (evaluate ~line 346 and render ~line 604)
   with `join_failure_error()` — the `JoinError` Display is dropped
   (closure param becomes `_`).
4. Add private helper `fn rendered_output(buf: Vec<u8>) -> Result<String,
   LanguageError>` that does `String::from_utf8(buf).map_err(|_|
   LanguageError::EvalFailure { class: ExpressionErrorClass::Conversion,
   position: None, detail: Some("rendered output is not valid
   UTF-8".to_string()) })`; replace BOTH non-UTF-8 arms (evaluate ~line 341
   and render ~line 599) with `rendered_output(buf)` calls.
5. In `evaluate`, change the template-lookup `map_err` (~line 330, currently
   `LanguageError::EvalError(format!("template lookup: {e}"))`) to
   `.map_err(|e| map_render_error(&e))` — identical to `render`'s lookup
   arm.
6. Append a `#[cfg(test)] mod tests { use super::*; ... }` child module at
   the bottom of `engine.rs` containing EXACTLY these five tests:
   a. `evaluate_timeout_maps_to_structured_timeout_class` — arrange:
      `ResolvedLimits { fuel: 100_000_000_000, execution_timeout_ms: 50,
      ..Default::default() }`, compile the existing calibrated template
      `{% autoescape "none" %}{% for i in range(0, 1000) %}{% for j in
      range(0, 1000) %}{{ i }}{% endfor %}{% endfor %}{% endautoescape %}`
      (same fixture as `lib.rs` `timeout_test`; ~130 ms render vs 50 ms
      budget) → act: `expr.evaluate(&Exchange::default()).await` → assert:
      expect_err + `match` exact `EvalFailure { class:
      ExpressionErrorClass::Timeout, position: None, detail: Some(d) }`
      with `assert_eq!(d, "minijinja execution timeout")`.
   b. `render_timeout_maps_to_structured_timeout_class` — arrange: define a
      local struct `ParkedGate(std::sync::Mutex<std::sync::mpsc::Receiver<()>>)`
      (bare `Receiver` is not `Sync` and `Object` requires `Send + Sync` —
      E0277 otherwise) implementing `minijinja::value::Object` with derive
      `Debug` and the minijinja 3.1.0 receiver signature
      `fn render(self: &Arc<Self>, f: &mut fmt::Formatter<'_>) ->
      fmt::Result` (plain `&self` is E0053); the render body locks the
      mutex and blocks: `let _ = self.0.lock().expect("gate").recv();` then
      writes to `f`; build the context as the ROOT map exposing the key the
      template reads:
      `let ctx = minijinja::context! { ctx => minijinja::Value::from_object(gate) };`
      (a bare gate object as root exposes no `ctx` key and strict undefined
      fails before the callback runs); limits
      `execution_timeout_ms: 50`, fuel default; source
      `{% autoescape "none" %}{{ ctx }}{% endautoescape %}` → act: KEEP the
      `Sender` alive across the call, then
      `render(source_str, &ctx, limits).await` → assert: exact
      `EvalFailure { Timeout, None, Some("minijinja execution timeout") }`
      → teardown: after the assertion, drop the `Sender` and end the test —
      the channel close releases the parked worker (`recv` returns `Err`)
      and the detached task unwinds harmlessly; do NOT add a
      `tokio::time::sleep` in the test body (would trip
      `cargo xtask lint-test-sleep`).
   c. `render_join_failure_maps_to_runtime_static` — arrange: local struct
      `PanickingGate;` (derive `Debug`) implementing `Object` whose render
      callback (same `self: &Arc<Self>` receiver signature) panics
      `panic!("gate panic: join-failure test")`; context =
      `minijinja::context! { ctx => minijinja::Value::from_object(PanickingGate) }`
      (root-map key required — strict lookup fails on a bare object);
      same source shape and default
      limits (timeout 5000 default is fine — the panic precedes any
      timeout) → act: `render("{% autoescape \"none\" %}{{ ctx }}{% endautoescape %}", &ctx, Default::default()).await` → assert: expect_err + exact
      `EvalFailure { Runtime, None, Some("minijinja render task failed") }`
      (this end-to-end pins the shared `join_failure_error()` helper that
      `evaluate`'s join arm also calls). Import `std::fmt`,
      `std::sync::Arc`, `std::sync::Mutex`, and
      `minijinja::value::Object` in the test module.
   d. `non_utf8_output_maps_to_conversion_static` — act:
      `rendered_output(vec![0xFF, 0xFE])` → assert: exact `Err(EvalFailure
      { Conversion, None, Some("rendered output is not valid UTF-8") })`
      via `match`.
   e. `template_lookup_error_maps_via_render_error_mapping` — PRESERVATION
      PIN: this calls the EXISTING unchanged `map_render_error` directly,
      so it passes both before and after this change (it is NOT a
      regression test for new behavior); it guards that the changed lookup
      wiring in `evaluate` (step 5) keeps producing exactly this mapping —
      verify that call site by inspection, since the lookup itself is an
      invariant arm (the name comes from the same compile) and cannot be
      triggered end-to-end. Act:
      `map_render_error(&minijinja::Error::new(minijinja::ErrorKind::
      TemplateNotFound, "missing"))` → assert: exact `EvalFailure {
      Runtime, None, Some(d) }` with `assert_eq!(d, "template not found")`
      (kind Display verified in minijinja 3.1.0).
7. Do NOT touch `lib.rs` (existing `timeout_test::
   timeout_fires_on_cpu_bound_render` keeps passing: its
   `msg.contains("timeout")` holds under the structured Display
   `evaluation failure: timeout: minijinja execution timeout`). Do NOT
   touch `map_render_error`'s STREAM_REFUSAL arm or `build_context_bounded`
   (documented out-of-scope in design.md). Do NOT touch
   `crates/components/camel-template` (`render_entry` owns its
   `TemplateReloadError::Render` mappings; out of scope).

**Tests:** (executable specs — see step 6 a-e for name/arrange/act/assert)
- Commands: `cargo test -p camel-language-minijinja evaluate_timeout_maps_to_structured_timeout_class`,
  `cargo test -p camel-language-minijinja render_timeout_maps_to_structured_timeout_class`,
  `cargo test -p camel-language-minijinja render_join_failure_maps_to_runtime_static`,
  `cargo test -p camel-language-minijinja non_utf8_output_maps_to_conversion_static`,
  `cargo test -p camel-language-minijinja template_lookup_error_maps_via_render_error_mapping`
  → expected: tests 6a, 6b, 6c, 6d FAIL to compile / fail before their step
  lands and ALL PASS after step 6; test 6e is a preservation pin that
  PASSES both before and after (it exercises the unchanged
  `map_render_error`); the pre-existing 71 lib tests + 7
  `tests/exact_diagnostics.rs` + 4 `tests/missing_value_semantics.rs` stay
  green.

**Acceptance:**
- `cargo test -p camel-language-minijinja` exits 0; report the per-target
  `test result:` counts (before: 71 lib + 7 + 4 = 82; expected after: 76
  lib + 7 + 4 = 87).
- `cargo clippy -p camel-language-minijinja --all-targets -- -D warnings`
  exits 0.
- `cargo fmt --check -p camel-language-minijinja` exits 0.
- Error-mapping inventory check: `grep -n "format!" crates/languages/
  camel-language-minijinja/src/engine.rs` must show `format!` ONLY at the
  unchanged compile-path arms (~144, ~156), the template-name hash
  (~260, `format!("t{:016x}", ...)`), and the two `build_context_bounded`
  S9 arms (~389, ~409) — and NOWHERE at the changed arms (~332 lookup,
  ~342 non-UTF-8, ~347 join, ~599 non-UTF-8, ~604 join). A `format!`
  appearing at any changed arm means a step was skipped.

- [x] 1.2
