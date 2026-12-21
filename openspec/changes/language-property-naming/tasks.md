# Tasks: language-property-naming

Single phase, grouped by crate. Order: 1.x then 2.x (independent crates, no
cross-task file overlap). Spec: `specs/language-value-boundary/spec.md`
(MODIFIED: "Read surface parity across evaluation modes", "Read-only
expressions cannot mutate the Exchange").

Unchanged-surface scenarios carried forward by the MODIFIED requirements
(Rhai readers/parity, JS readers live-view, all Rhai read-only rejections)
are pinned by the EXISTING suites — `cargo test -p camel-language-rhai` and
`cargo test -p camel-language-js` are the verification lanes; no task owns
them and no task may weaken them.

MiniJinja templates MUST be wrapped in `{% autoescape "none" %}…{% endautoescape %}`
— bare interpolations fail at CREATION (`autoescape_validator.rs:237-240`,
`MissingWrapper`), not at render.

## camel-language-minijinja

### Task 1.1: `properties` context alias in the template context

**Files:**
- `crates/languages/camel-language-minijinja/src/engine.rs` (modified)
- `crates/languages/camel-language-minijinja/tests/missing_value_semantics.rs` (modified)

**Steps:**
1. In the context map built at `engine.rs:441-444`, add a new entry directly
   after the `"exchangeProperty"` entry:
   `("properties".to_string(), minijinja::Value::from(minijinja::value::Serde(&exchange.properties)))`
   — byte-for-byte the same value expression the `exchangeProperty` entry
   uses. Do NOT remove or alter the `exchangeProperty` entry.
2. In `MeasurementCtx` (`engine.rs:549-553`), add a second field
   `properties: &'a HashMap<String, Value>` placed after
   `exchange_property`, so the `max-context-size` sizing pass
   (`engine.rs:399-412`) serializes both names. Update the single
   `MeasurementCtx` construction site (`:402`) to pass the same
   `&exchange.properties` reference to both fields.
3. Update the doc comment(s) in `crates/languages/camel-language-minijinja/src/engine.rs`
   that enumerate the template context entries (search for `exchangeProperty`
   in `///` comments and the module header) to read: context entries are
   `body`, `headers`, `exchangeProperty`, and `properties` (an alias for the
   same Exchange property map; `exchangeProperty` kept for back-compat).
4. In `crates/languages/camel-language-minijinja/tests/missing_value_semantics.rs`,
   change `assert_undefined_render_error` (`:16-23`) to return the error:
   signature `-> camel_language_api::LanguageError`, body keeps the
   `expect_err` + contains-assert and ends with `err` (the function returns
   the error itself, not a Result). Update the two
   existing call sites to `let _ = assert_undefined_render_error(...);`
   (clippy-clean; no behavior change for them).

**Tests:**
- `properties_alias_matches_exchange_property`:
  setup: build `Exchange::new(Message::default())`, call
  `ex.set_property("k", "v")` (camel-api `exchange.rs:228`).
  action: compile `{% autoescape "none" %}{{ properties.k }}{% endautoescape %}`
  and `{% autoescape "none" %}{{ exchangeProperty.k }}{% endautoescape %}`
  via `MinijinjaLanguage::default().create_expression(...)`, evaluate both
  against the same exchange.
  assert: both renders return `Value` equal to `"v"` (`assert_eq!` on the
  rendered values).
  command: `cargo test -p camel-language-minijinja --test missing_value_semantics properties_alias_matches_exchange_property`
  expected: FAIL before step 1 (strict undefined: `properties` missing),
  PASS after.
- `properties_alias_missing_key_is_strict_undefined`:
  setup: `empty_exchange()` from the same file.
  action: compile `{% autoescape "none" %}{{ properties.missing }}{% endautoescape %}`
  and `{% autoescape "none" %}{{ exchangeProperty.missing }}{% endautoescape %}`,
  evaluate both against the empty exchange; capture both errors via the
  now-returning `assert_undefined_render_error`.
  assert: `assert_eq!(err_properties.to_string(), err_exchange.to_string())`
  — the alias must produce the identical redacted undefined-path text as
  `exchangeProperty` (pins the spec's "same undefined-path error class"
  deterministically).
  command: `cargo test -p camel-language-minijinja --test missing_value_semantics properties_alias_missing_key_is_strict_undefined`
  expected: PASS before and after step 1 — REGRESSION PIN, no pre/post
  discrimination (an unknown top-level `properties` name already trips
  strict-undefined with the same redacted text pre-change; the `assert_eq!`
  only becomes meaningful with the alias present). A FAIL after
  implementation means the alias produces a different error text than
  `exchangeProperty` — that is the defect signal.

**Acceptance:**
- `cargo test -p camel-language-minijinja` exits 0 (all existing tests stay
  green, the two new tests pass).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-language-minijinja --all-targets -- -D warnings`
  exits 0.
- `grep -c '"exchangeProperty"' crates/languages/camel-language-minijinja/src/engine.rs`
  still ≥ 1 (back-compat entry untouched).

- [x] 1.1

### Task 1.2: `max-context-size` boundary pin + README enumeration

**Files:**
- `crates/languages/camel-language-minijinja/tests/exact_diagnostics.rs` (modified)
- `crates/languages/camel-language-minijinja/README.md` (modified)

**Steps:**
1. In `crates/languages/camel-language-minijinja/tests/exact_diagnostics.rs`,
   reuse the existing `max_context_size` limits harness (`:67-70`, pattern
   of `max_context_size_text_is_pinned` at `:153`) to add the boundary test
   from the blessed spec: empty body, no headers, only property `k` = `"v"`
   (via `ex.set_property("k", "v")`).
2. In `crates/languages/camel-language-minijinja/README.md`, change the S3
   bullet (`:42`) from "Templates see only `body`, `headers`, and
   `exchangeProperty`" to "Templates see only `body`, `headers`,
   `exchangeProperty`, and `properties` (an alias for the same Exchange
   property map)". Keep the S3 heading and the rest of the bullet unchanged.

**Tests:**
- `properties_entry_counts_toward_max_context_size`:
  setup: exchange with `Body::Empty`, no headers, `set_property("k", "v")`.
  action: render `{% autoescape "none" %}x{% endautoescape %}` twice through
  the language with `max_context_size: Some(76)` and
  `max_context_size: Some(75)` (harness at `:67-70`).
  assert: limit 76 succeeds; limit 75 fails with the pinned context-size
  error text — assert the error string contains
  `"max-context-size 75 bytes exceeded"` (same wording as `:163`).
  command: `cargo test -p camel-language-minijinja --test exact_diagnostics properties_entry_counts_toward_max_context_size`
  expected: FAIL before Task 1.1 step 2 — specifically the 75-limit refusal
  assertion fails, because the pre-alias context serializes to 53 bytes and
  BOTH limits accept it (the 76-limit success assertion passes pre-change
  too). PASS after Task 1.1 (exactly 76 bytes: 76 succeeds, 75 refuses).
  If the byte count differs from 76 because of serde layout, STOP and
  report `test-design-gap: measured <N> bytes` — do not silently adjust the
  boundary.

**Acceptance:**
- `cargo test -p camel-language-minijinja --test exact_diagnostics` exits 0.
- `cargo fmt --check --all` exits 0.
- `grep -c 'and \`properties\` (an alias for the same Exchange' crates/languages/camel-language-minijinja/README.md`
  equals 1 (exact doc-text check).

- [x] 1.2

## camel-language-js

### Task 2.1: `camel.set_header(name, value)` mutator binding

**Files:**
- `crates/languages/camel-language-js/src/bindings.rs` (modified)
- `crates/languages/camel-language-js/src/engines/boa.rs` (modified)
- `crates/languages/camel-language-js/src/expression.rs` (modified)

**Steps:**
1. In `build_camel_global` in
   `crates/languages/camel-language-js/src/bindings.rs`, directly after the
   `set_property` block (`:241-262`), add a `set_header` block mirroring it
   exactly, including the `let set_header_fn` binding and error
   propagation:
   ```rust
   let set_header_js = match read_only {
       Some(sentinel) => throwing_mutator(sentinel, ctx),
       None => {
           let headers_set = headers_reader.clone();
           let set_header_fn = NativeFunction::from_copy_closure_with_captures(
               move |_this, args, headers, ctx| {
                   let key = key_arg(args, ctx)?;
                   let val = args.get(1).cloned().unwrap_or(JsValue::undefined());
                   let data_obj = map_data(headers, "headers", ctx)?;
                   data_obj.set(js_string!(key.as_str()), val, false, ctx)?;
                   Ok(JsValue::undefined())
               },
               headers_set,
           );
           JsValue::from(set_header_fn.to_js_function(ctx.realm()))
       }
   };
   camel
       .set(js_string!("set_header"), set_header_js, false, ctx)
       .map_err(host_error)?;
   ```
   Capture the SAME `headers_reader` map object (`:143`) `camel.headers`
   wraps so writes land in the live headers backing data and the existing
   write-back picks them up (no write-back changes). In read-only mode the
   same `throwing_mutator(sentinel, ctx)` sentinel is installed, exactly as
   `set_property` does.
2. Update the `build_camel_global` doc comment (`bindings.rs:129-134`) to
   list `set_header` beside `set_property` as a mutator that throws the
   read-only sentinel when `read_only` is `Some`.

**Tests:**
- `test_set_header_function_mutation_propagates` (in
  `crates/languages/camel-language-js/src/engines/boa.rs`, beside
  `test_set_property_function_mutation_propagates` at `:346`):
  setup: `BoaEngine::default()`, `make_exchange()`.
  action: `engine.eval("camel.set_header('newhdr', 'newval'); 'done'", ex)`.
  assert: `result.return_value.as_str() == Some("done")` and
  `result.headers.get("newhdr").unwrap().as_str() == Some("newval")`
  (result-field pattern at `boa.rs:250`).
  command: `cargo test -p camel-language-js --lib test_set_header_function_mutation_propagates`
  expected: FAIL before step 1 (`camel.set_header` is undefined → eval
  error), PASS after.
- `test_set_header_writes_exchange_back` (in
  `crates/languages/camel-language-js/src/expression.rs`, in the existing
  `#[cfg(test)]` module using `JsLanguage` + `make_exchange` — the Boa
  result map alone does not prove Exchange write-back):
  setup: `JsLanguage`-based mutating expression via
  `create_mutating_expression` (`language.rs:140`), exchange without
  header `k`.
  action: create with source
  `"camel.set_header('k', 'v'); camel.headers.get('k')"`, evaluate against
  the exchange.
  assert: the evaluated value's text is `Some("v")` (live read inside the
  script) AND `ex.input.headers.get("k").and_then(|v| v.as_str()) ==
  Some("v")` — the actual Exchange carries the header after evaluation.
  command: `cargo test -p camel-language-js --lib test_set_header_writes_exchange_back`
  expected: FAIL before step 1 (eval error: `camel.set_header` undefined),
  PASS after step 1.

**Acceptance:**
- `cargo test -p camel-language-js --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-language-js --all-targets -- -D warnings` exits 0.
- The read-only compile-time scanner tests stay green unchanged
  (`camel.set_header` direct and computed-member calls still rejected —
  existing tests `expression.rs:1865,1910`).

- [x] 2.1

### Task 2.2: read-only runtime refusal pin + JS docs

**Files:**
- `crates/languages/camel-language-js/src/expression.rs` (modified)
- `crates/languages/camel-language-js/README.md` (modified)
- `crates/languages/camel-language-js/CONTEXT.md` (modified)

**Steps:**
1. In `crates/languages/camel-language-js/src/expression.rs`, in the
   `js_dynamic_mutations_fail_loudly` test (`:2008+`, cases array at
   `:2012-2021`), add the case
   `"const m=camel.set_header;m(\"k\",\"v\");true"` directly after the
   existing `const m=camel.set_property;m(\"k\",1);true` case. Strengthen
   the loop's detail assertion to check the typed refusal reason exactly:
   `detail.contains(READ_ONLY_MUTATION_REASON)` (const at `:118`, in scope
   for the test module) in ADDITION to the existing `"script:"` check — the
   unsupported-engine error also contains `script:` (`:117-124`), so the
   reason constant is what distinguishes a read-only refusal.
2. In `crates/languages/camel-language-js/README.md`, add a row to the
   bindings table directly after the `camel.set_property` row (`:17`):
   `| \`camel.set_header(name, value)\` | Writes an exchange header |`.
3. In `crates/languages/camel-language-js/CONTEXT.md`, add `set_header` to
   the throwing-mutator list at `:105-107`: "The `camel` mutator functions
   (`set_property`, `set_header`, `headers.set`, `headers.remove`,
   `properties.set`, `properties.remove`) are installed as throwing host
   functions…". Also add a `camel.set_header` row to the `:70` bindings
   table, mirroring the `camel.properties` row's wording.

**Tests:**
- `js_dynamic_mutations_fail_loudly` (extended):
  setup: existing harness (`JsLanguage::new()`, `make_exchange()`).
  action: the new case compiles on the read-only path, then evaluates.
  assert: per the loop — creation succeeds, evaluation fails with
  `LanguageError::EvalFailure { class: ExpressionErrorClass::Runtime,
  position: None, detail: Some(d) }` where `d` contains
  `READ_ONLY_MUTATION_REASON` and points at `script:`, no exchange data
  leaked, and `!ex.input.headers.contains_key("k")` (already asserted at
  `:2052`).
  command: `cargo test -p camel-language-js --lib js_dynamic_mutations_fail_loudly`
  expected: FAIL after step 1 is applied but BEFORE Task 2.1 step 1 (with
  the case installed and the binding absent, `camel.set_header` is
  `undefined`, the call throws a TypeError, and no typed read-only refusal
  is produced); PASS once Task 2.1's binding exists. The pre-extension
  suite passing without the case is NOT a before-state for this pin.

**Acceptance:**
- `cargo test -p camel-language-js` exits 0 (lib + integration).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-language-js --all-targets -- -D warnings` exits 0.
- `grep -c 'camel.set_header(name, value)' crates/languages/camel-language-js/README.md`
  equals 1 (exact table-row check).
- `grep -c '\`set_property\`, \`set_header\`' crates/languages/camel-language-js/CONTEXT.md`
  equals 1 (exact throwing-mutator-list check).

- [x] 2.2

## Verification (change-level)

### Task 3.1: change-level verification

**Files:** none (verification only)

**Steps:**
1. Run the full per-crate lanes in order and record exit codes:
   `cargo test -p camel-language-minijinja`,
   `cargo test -p camel-language-js`,
   `cargo test -p camel-language-rhai` (rhai regression lane — unchanged
   surface must stay green),
   `cargo fmt --check --all`,
   `cargo clippy -p camel-language-minijinja -p camel-language-js
   --all-targets -- -D warnings`.
2. Run `cargo build --workspace` and record the exit code.
3. Run `openspec validate language-property-naming --type change --json`
   and verify `.items[0].valid == true` and `.items[0].issues` is empty.

**Tests:** none beyond the commands above (this task IS the verification).

**Acceptance:**
- Every command in steps 1-3 exits 0 / reports valid with no issues.
- Any failure loops back to the owning task (1.x or 2.x) before this
  checkbox is marked.

- [x] 3.1
