# Tasks: simple-body-size-functions

Single phase. No parser or evaluator changes: the tests pin shipped behavior
(they pass on first run — the TDD red step does not apply), the docs correct
the closed-surface wording.

## camel-language-simple

### Task 1.1: Pin unknown-function parse errors and field-path readings in tests

**Files:**
- `crates/languages/camel-language-simple/tests/scalar_expressions.rs` (modified)
- `crates/languages/camel-language-simple/tests/template_mode.rs` (modified)

**Steps:**
1. In `tests/scalar_expressions.rs`, follow the existing setup helpers (the
   file already imports `camel_language_api::{Body, Exchange, Language,
   LanguageError, Value}` and `serde_json::json`). For each new test, match on
   `LanguageError::ParseError { reason, .. }` and assert
   `reason.contains("unknown function")` — the existing `assert_parse_error`
   helper (file lines ~53-58) checks only the variant, so do the reason
   assertion inline in these tests.
2. Add predicate-mode rejection tests via
   `SimpleLanguage::new().create_predicate(src)` for:
   `${body.size()} > 5`, `${body.isEmpty()} == false`, `size() > 5`,
   `isEmpty() == false`.
3. Add the known-calls compile test via `create_predicate` for
   `has_header('trace') && (int(header.n) > 5 || default(header.n, '0') == '0')`
   — assert `Ok`.
4. Add field-path evaluation tests via `create_expression("${body.size}")` +
   `evaluate`: with a `Bytes` body built as `Body::from(Vec::<u8>::new())`
   (empty; the tests tree has no `bytes` dev-dependency) assert
   `Value::Null`; with `Body::Json(json!({"size": 3}))` assert
   `Value::Number(3.into())`.
5. In `tests/template_mode.rs`, add a table-driven test over the four
   template sources `count=${body.size()}`, `empty=${body.isEmpty()}`,
   `n=${size()}`, `e=${isEmpty()}` via `create_expression` — each returns
   `LanguageError::ParseError` with reason containing `unknown function`.
6. In `tests/template_mode.rs`, add the delegate-opacity test:
   `create_expression("${rhai:body.size()}")` returns `Ok` (the delegate
   payload is opaque; no registry or rhai installation is needed — delegate
   resolution happens per evaluation).

Test names (new, no collisions with existing tests in the files):
`receiver_size_call_is_unknown_function`,
`receiver_is_empty_call_is_unknown_function`,
`bare_size_and_is_empty_calls_are_unknown_functions`,
`known_calls_still_compile`,
`body_size_without_parens_is_null_on_bytes`,
`body_size_json_key_resolves_natively` in `scalar_expressions.rs`;
`unknown_call_forms_fail_in_template_slots`,
`delegate_payload_is_opaque` in `template_mode.rs`.

**Tests:**
- `receiver_size_call_is_unknown_function`: no setup beyond the language
  instance → `create_predicate("${body.size()} > 5")` → assert
  `LanguageError::ParseError` and `reason.contains("unknown function")`;
  command `cargo test -p camel-language-simple --test scalar_expressions
  receiver_size_call_is_unknown_function`; expected pass on first run.
- `receiver_is_empty_call_is_unknown_function`: same shape with
  `${body.isEmpty()} == false`; same command and expectation.
- `bare_size_and_is_empty_calls_are_unknown_functions`: loop over
  `size() > 5` and `isEmpty() == false` → each is
  `ParseError` + `unknown function` reason; expected pass.
- `known_calls_still_compile`: `create_predicate` of the seven-name source →
  assert `Ok(..)`; expected pass.
- `body_size_without_parens_is_null_on_bytes`: exchange with empty `Bytes`
  body → evaluate `${body.size}` → `Value::Null`; expected pass.
- `body_size_json_key_resolves_natively`: exchange with
  `Body::Json(json!({"size": 3}))` → evaluate `${body.size}` →
  `Value::Number(3)`; expected pass.
- `unknown_call_forms_fail_in_template_slots`: loop over the four template
  sources → each `ParseError` + `unknown function`; command
  `cargo test -p camel-language-simple --test template_mode
  unknown_call_forms_fail_in_template_slots`; expected pass.
- `delegate_payload_is_opaque`: `create_expression("${rhai:body.size()}")` →
  `Ok`; expected pass.

**Acceptance:**
- `cargo test -p camel-language-simple` exits 0; counts go from the baseline
  277 lib / 35 scalar_expressions / 32 template_mode to 277 / 41 / 34 (8 new
  tests, 0 removed). Record both counts in the task report.
- `git diff --stat` shows no change under
  `crates/languages/camel-language-simple/src/`.
- `cargo fmt --check --all` exits 0 and
  `cargo clippy -p camel-language-simple --all-targets -- -D warnings` exits 0.

- [x] 1.1

### Task 1.2: Document the closed call surface in crate CONTEXT.md and README.md

**Files:**
- `crates/languages/camel-language-simple/CONTEXT.md` (modified)
- `crates/languages/camel-language-simple/README.md` (modified)

**Steps:**
1. In `CONTEXT.md` "Bounded scalar expressions", replace the "exactly five
   calls: `int(E)`, `string(E)`, `default(a, b)`, `min(E, E)`, and `max(E,
   E)`" list with the seven-name closed set: `int(E)`, `string(E)`,
   `default(a, b)`, `min(E, E)`, `max(E, E)`, `has_header(key)`,
   `has_property(key)` (arities 1/1/2/2/2/1/1). Keep the existing sentence
   about wrong arity and unknown names being parse errors.
2. In `CONTEXT.md`, add one short paragraph (ASD-STE100 tone, no AI slop)
   stating: receiver method-call syntax over lookups — `${body.size()}`,
   `${body.isEmpty()}` — and the bare calls `size()`, `isEmpty()` are
   `unknown function` parse errors; Simple has no OGNL-style method
   invocation; a dotted lookup without `(` stays a body-field path; routes
   that need body size or emptiness predicates use a delegate language (for
   example `${rhai:...}`) or precompute the value into a header or property.
   Cite canon paths inside inline code only (for example
   `openspec/specs/simple-language/spec.md`); no Markdown links, no
   `file.rs:NNN` locators (`cargo xtask lint-context-citations` Rule A/D).
3. In `CONTEXT.md` "Authority" section, fix the stale citation that points at
   `openspec/changes/simple-scalar-expressions/specs/language-value-boundary/spec.md`
   (that change is archived) — point it at the archived change path under
   `openspec/changes/archive/2026-10-28-simple-scalar-expressions/` and the
   canon `openspec/specs/language-value-boundary/spec.md`. Verify the
   archived directory name with `ls openspec/changes/archive/ | grep
   simple-scalar` before writing it.
4. In `README.md` "Supported Expressions", add a call-syntax note listing the
   seven-name closed function set, and a rejection note: method-call syntax
   over lookups (`${body.size()}`, `${body.isEmpty()}`) fails compilation
   with the `unknown function` parse error; use `${rhai:...}` or a
   precomputed header/property for body size or emptiness predicates.
5. In `README.md`, correct the compound-predicate example row that advertises
   `${body} != null && ${body} != ''` as "Body is present and non-empty"
   (README line ~44): an empty `Bytes` body satisfies it, so it is not a
   general emptiness test. Reword the row to say what it actually checks
   (non-null, non-empty-text bodies) and keep the size/emptiness guidance in
   the new call-syntax note.
6. Keep the docs at "for example `${rhai:...}`" with no per-variant
   behavior promises for the delegate.

**Tests:**
- Documentation-only task; no Rust tests. Verification commands:
  - `grep -c "has_header" crates/languages/camel-language-simple/CONTEXT.md`
    and the same for `README.md` — both ≥ 1 (seven-name set listed).
  - `grep -n "five calls" crates/languages/camel-language-simple/CONTEXT.md`
    — exactly 1 hit pre-edit (line 47; the phrase wraps after "exactly" on
    line 46, so grep for the contiguous `"five calls"`), 0 hits post-edit.
    Keep the new wording on one line so the check stays falsifiable.
  - `grep -c "has_property" crates/languages/camel-language-simple/CONTEXT.md`
    and
    `grep -c "has_property" crates/languages/camel-language-simple/README.md`
    — both ≥ 1 (full seven-name set listed).
  - `grep -n "unknown function" crates/languages/camel-language-simple/CONTEXT.md`
    and
    `grep -n "unknown function" crates/languages/camel-language-simple/README.md`
    — both ≥ 1 (rejection stated).
  - `grep -n "Body is present and non-empty" crates/languages/camel-language-simple/README.md`
    — zero hits (wrong row removed).

**Acceptance:**
- The four grep checks above return the stated hit counts.
- `cargo xtask lint-context-citations` exits 0 from the worktree.
- `cargo xtask lint-doc-links` exits 0 from the worktree.
- No file under `crates/languages/camel-language-simple/src/` changes.
- `cargo test -p camel-language-simple` still exits 0 (docs-only change).

- [x] 1.2
