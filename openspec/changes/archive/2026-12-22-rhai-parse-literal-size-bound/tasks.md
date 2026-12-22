# Tasks: rhai-parse-literal-size-bound

Single-phase change (design.md has no `## Phases` section). Spec coverage
note: the blessed delta's four NEW parse-time scenarios are owned by Task
1.1's five tests (mapping below); the eight unchanged canon scenarios are
already owned by existing crate tests (eval-time limit-detail tests,
lib.rs:6236+ `limit_detail_names_*`; compile-time depth tests, lib.rs:~6555)
and MUST stay green.

## camel-language-rhai

### Task 1.1: Map parse-time `LiteralTooLarge` to configured-bound reasons in `compile_error_to_parse_error`

**Files:**
- `crates/languages/camel-language-rhai/src/lib.rs` (modified)

**Steps:**
1. RED: in the `#[cfg(test)]` module of `crates/languages/camel-language-rhai/src/lib.rs`,
   after `depth_error_reason_applies_on_mutating_path` (ends ~line 6626)
   and before the `rhai-lazy-property-binding` test section, add exactly the
   five test functions specified below (names, setups, actions, asserts — no
   additional test design; if a needed test is not specified here, STOP and
   report `test-design-gap: <what>` instead of inventing one). Run
   `cargo test -p camel-language-rhai --lib` and record the result: tests
   `array_literal_parse_error_names_custom_max_array_size`,
   `map_literal_parse_error_names_custom_max_map_size`,
   `string_literal_parse_error_names_custom_max_string_size`, and
   `array_literal_parse_error_names_default_bound_when_unconfigured` must
   FAIL (current reason is rhai's own Display text); the guard test
   `parse_literal_too_large_unknown_label_keeps_rhai_text` must PASS (it
   pins the existing verbatim-text fallback).
2. In `compile_error_to_parse_error` (`crates/languages/camel-language-rhai/src/lib.rs:280`),
   replace the current `if matches!(e.err_type(), rhai::ParseErrorType::ExprTooDeep)`
   reason selection (its `if` branch returns the two-candidate depth string
   `max-expression-depth {d} or max-function-expression-depth {f} exceeded`,
   its `else` branch returns `e.to_string()`) with the full `match e.err_type()`
   from design.md:
   `ExprTooDeep` arm unchanged (`max-expression-depth {d} or
   max-function-expression-depth {f} exceeded` with both resolved bounds);
   `LiteralTooLarge(label, _)` arm matching the label:
   `"Size of array literal"` → `format!("max-array-size {} exceeded", r.max_array_size)`,
   `"Number of properties in object map literal"` → `format!("max-map-size {} exceeded", r.max_map_size)`,
   `"Length of string"` → `format!("max-string-size {} exceeded", r.max_string_size)`,
   any other label → `e.to_string()`;
   remaining `_ => e.to_string()`. `r` is the existing
   `resolve_rhai_limits(limits)` binding already in scope.
3. Extend the doc comment of `compile_error_to_parse_error` by one sentence:
   recognized parse-time `LiteralTooLarge` labels map like the eval-time
   mapper to `<limit-name> {resolved bound} exceeded` (label used for
   classification only, never rendered); an unrecognized label keeps rhai's
   own text verbatim.
4. GREEN: `cargo test -p camel-language-rhai --lib` — all five new tests
   pass and no existing test regresses.
5. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-language-rhai --all-targets -- -D warnings`;
   fix any issues they report in the touched file.

**Tests:** (executable spec — name, setup, action, assert)
- `array_literal_parse_error_names_custom_max_array_size`:
  setup: `RhaiLanguage::with_limits(RhaiLimitsConfig { max_array_size: Some(4), ..Default::default() })`;
  action: `lang.create_expression("[1, 2, 3, 4, 5]")`;
  assert: result is `Err(LanguageError::ParseError { reason, .. })` with
  `reason == "max-array-size 4 exceeded"` (exact equality);
  command: `cargo test -p camel-language-rhai --lib array_literal_parse_error_names_custom_max_array_size`;
  expected: FAIL before step 2 (rhai's own text), PASS after.
- `map_literal_parse_error_names_custom_max_map_size`:
  setup: `RhaiLanguage::with_limits(RhaiLimitsConfig { max_map_size: Some(3), ..Default::default() })`;
  action: `lang.create_expression("#{a: 1, b: 2, c: 3, d: 4}")`;
  assert: `Err(LanguageError::ParseError { reason, .. })` with
  `reason == "max-map-size 3 exceeded"` (exact equality);
  command: `cargo test -p camel-language-rhai --lib map_literal_parse_error_names_custom_max_map_size`;
  expected: FAIL before step 2, PASS after.
- `string_literal_parse_error_names_custom_max_string_size`:
  setup: `RhaiLanguage::with_limits(RhaiLimitsConfig { max_string_size: Some(8), ..Default::default() })`;
  action: `lang.create_expression("\"abcdefghi\"")` (nine-byte ASCII string
  literal — the tokenizer guard is byte-length);
  assert: `Err(LanguageError::ParseError { reason, .. })` with
  `reason == "max-string-size 8 exceeded"` (exact equality);
  command: `cargo test -p camel-language-rhai --lib string_literal_parse_error_names_custom_max_string_size`;
  expected: FAIL before step 2, PASS after.
- `parse_literal_too_large_unknown_label_keeps_rhai_text` (guard test —
  pins the unrecognized-label branch):
  setup: construct `let e = rhai::ParseError(Box::new(rhai::ParseErrorType::LiteralTooLarge("Size of weird literal".to_string(), 7)), rhai::Position::NONE);`
  — field 0 of `ParseError` is `pub Box<ParseErrorType>` (rhai 1.27.0
  `types/parse_error.rs:288-293`; no `From<ParseErrorType>` impl, so the
  payload must be boxed); `rhai::Position::NONE` so `Display` appends no
  position suffix — `rhai 1.27.0 parse_error.rs:295-303`; construction
  precedent: the constructed `EvalAltResult` tests around lib.rs:6356;
  action: `super::compile_error_to_parse_error(&e, "script", &RhaiLimitsConfig::default())`
  (private free fn, qualified like the `super::` constructed-error precedent
  at lib.rs:6343/6357 — `mod tests` has no glob import);
  assert: result is `LanguageError::ParseError { reason, .. }` with
  `reason == "Size of weird literal exceeds the maximum limit (7)"` (exact
  rhai Display text, no kebab-name rewrite);
  command: `cargo test -p camel-language-rhai --lib parse_literal_too_large_unknown_label_keeps_rhai_text`;
  expected: PASS before AND after step 2 (regression guard for the
  verbatim-text asymmetry against the eval-time `data-size limit exceeded`
  fallback).
- `array_literal_parse_error_names_default_bound_when_unconfigured`:
  setup: `RhaiLanguage::new()` (all limits unconfigured — resolves to
  rust-camel runtime defaults, `max_array_size` default 10_000);
  action: `lang.create_expression(&format!("[{}]", format!("1, ").repeat(10_000) + "1"))`
  (10 001-element array literal);
  assert: `Err(LanguageError::ParseError { reason, .. })` with
  `reason == "max-array-size 10000 exceeded"` (exact equality — the
  resolved default bound is named);
  command: `cargo test -p camel-language-rhai --lib array_literal_parse_error_names_default_bound_when_unconfigured`;
  expected: FAIL before step 2, PASS after.

**Acceptance:**
- `cargo test -p camel-language-rhai --lib` exits 0 with exactly 326 passed,
  0 failed (baseline 321 + 5 new).
- `cargo test -p camel-language-rhai` exits 0 with 369 passed total across
  all suites, 0 failed (baseline 364 + 5 new).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-language-rhai --all-targets -- -D warnings` exits 0.
- `git diff --stat` shows changes ONLY in
  `crates/languages/camel-language-rhai/src/lib.rs` (the mapper, its doc
  comment, and the test module): `compile_error_to_parse_error` stays
  private; eval-time fns (`eval_alt_detail`, `data_too_large_detail`,
  `eval_alt_class`) byte-identical; no public API change; no new `unwrap()`
  (tests use `expect`/match like the existing suite).

- [x] 1.1
