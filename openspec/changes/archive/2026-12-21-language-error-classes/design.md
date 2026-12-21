# Design: language-error-classes

## Canon (read + quoted)

- `ExpressionErrorClass` (`crates/camel-api/src/error.rs:89-106`): 8 classes —
  `Runtime, Arithmetic, TypeMismatch, FunctionNotFound, Limit, Timeout,
  Conversion, Parse`. Doc: `Limit` = "a configured evaluation limit was
  exceeded"; `Timeout` = "evaluation exceeded its time budget"; `Conversion` =
  "the result or input body could not be converted to the declared destination
  type".
- `LanguageError` (`crates/languages/camel-language-api/src/error.rs:6-37`):
  legacy `EvalError(String)` is free-form ("evaluation error: {0}");
  structured `EvalFailure { class, position, detail }` — "detail is optional
  already-redacted diagnostic text: the emitting crate MUST strip exchange
  data before storing it". `class()` helper maps `EvalError(_) → Runtime` for
  metric/span purposes but carries no fixed cause.
- Canon spec `openspec/specs/language-value-boundary/spec.md`, "Evaluation
  errors carry typed diagnostics" (lines 63-90):
  - "The class set SHALL include at least: runtime, arithmetic,
    type-mismatch, function-not-found, limit, timeout, conversion, parse."
  - xpath pinned: "input-size failure → limit, body coercion failure →
    conversion ... genuine evaluation failure → runtime" (xpath
    `src/lib.rs:238-240` uses detail exactly `input exceeds maximum allowed
    size`; `extract_xml` at `lib.rs:105-125` uses `body is not XML and cannot
    be coerced` / `body coercion did not produce XML`).
  - Redaction: "Free-form payloads (`EvalError`, `ParseError` reason) SHALL
    keep `cause: None`. Newly generated language diagnostics SHALL never place
    the raw body or provider error text into the cause" (lines 83-86); "Every
    language error class whose text can embed values SHALL be reduced to class
    plus position" (lines 185-198).
  - Structured payloads ride `to_expression_failed` as fixed cause
    `Processor error: <detail>` (lines 74-82).

## Audit — every error mapping in the two crates' evaluate/predicate paths

### camel-language-jsonpath/src/lib.rs (evaluate + predicate path)

| Site (file:line) | Current | Target | Canon rule |
|---|---|---|---|
| `extract_json` Text oversized (155-158) | `EvalError(format!("input size {} bytes exceeds limit of {limit} bytes"))` — embeds sizes (numbers only, but legacy) | `EvalFailure { class: Limit, position: None, detail: Some("input exceeds maximum allowed size") }` — xpath's exact text | xpath parity scenario (spec 100-108); payload-free static |
| `extract_json` Text invalid JSON (163-167) | `EvalFailure { Conversion, None, Some("body is not valid JSON") }` | KEEP (already structured; existing test pin at 559-577) | matches spec's fixed-payload model (jsonpath uses Conversion where xpath uses Parse — intentional, per mission) |
| `extract_json` other-body coercion failure (174-176) | `EvalError(format!("body is not JSON and cannot be coerced: {e}"))` — embeds engine/converter error Display (provider text; can carry body fragments e.g. serde quotes) | `EvalFailure { class: Conversion, position: None, detail: Some("body is not JSON and cannot be coerced") }` | xpath parity (`extract_xml` 111-115); redaction: `{e}` removal |
| `extract_json` coercion-did-not-produce-JSON (182-184) | `EvalError("body coercion did not produce JSON")` (static text, legacy variant) | `EvalFailure { class: Conversion, position: None, detail: Some("body coercion did not produce JSON") }` | xpath parity (118-122) |
| `run_query_all` engine failure (192) | `EvalError(format!("jsonpath query '{query}' failed: {e}"))` — embeds query string + engine Display | `EvalFailure { class: Runtime, position: None, detail: Some("jsonpath query evaluation failed") }` | redaction canon: query text = script text, engine Display = provider text — both banned; class per spec 130-134 |
| `check_depth` nesting exceeded (113-115) | `EvalError(format!("JSON nesting depth {current} exceeds limit of {max_depth}"))` | KEEP this slice — catalog only; numbers-only text, no payload leak. Follow-up candidate: `EvalFailure { Limit, ... }` | out of enumerated mission scope |
| `create_expression`/`create_predicate` parse failures (276-305) | `ParseError { expr, reason }` | KEEP — compile path, not evaluate/predicate; variant contract carries script + reason | spec treats ParseError as free-form (cause: None) |
| predicate strict TypeMismatch (245-250) | structured `TypeMismatch` (type names only) | KEEP | type-name-only payloads are canon-clean |

### camel-language-minijinja/src/engine.rs (evaluate path; `render` standalone)

| Site (file:line) | Current | Target | Canon rule |
|---|---|---|---|
| `evaluate` non-UTF-8 Body::Bytes (310-313) | `ConversionError { source_type: "Body::Bytes", target: "body" }` | KEEP — already structured, type-name-only | canon-clean; existing test pin (lib.rs:769-773) |
| `build_context_bounded` S9 context-size arms (389-392, 409-411) | `EvalError(format!("max-context-size {N} bytes exceeded[ (body bytes alone: M)]"))` | KEEP this slice — catalog only; numbers-only, no payload text; not in the enumerated review set. Follow-up candidate: `Limit` | shared with external camel-template (signature is `pub`); changing shape here touches the component contract — out of scope |
| `evaluate` template lookup (330-332) | `EvalError(format!("template lookup: {e}"))` — embeds engine Display (template name is a hash, but engine text is provider text) | route through `map_render_error(&e)` → structured (kind-based class, static kind detail) — identical to `render`'s lookup arm (589); pinned by test #10 (kind Display `template not found` verified in minijinja 3.1.0) | redaction + consistency; template names are internal (`t{:016x}`) so failure is an invariant breach — Runtime class via kind mapping is correct |
| `evaluate` render failure (340) | `map_render_error` → structured (Parse/FunctionNotFound/Limit/TypeMismatch/Runtime + static kind detail) | KEEP | already canon-clean (269-298) |
| `evaluate` non-UTF-8 output (341-342) | `EvalError(format!("non-utf8 output: {e}"))` — embeds FromUtf8Error Display | extract shared `rendered_output(buf) -> Result<String, LanguageError>` used by BOTH paths; returns `EvalFailure { class: Conversion, position: None, detail: Some("rendered output is not valid UTF-8") }` (341, 599); pinned by test #9 | Conversion class = result not convertible to destination type; invariant arm (minijinja emits UTF-8), untriggerable today — helper unit-tested with invalid bytes |
| `evaluate` spawn_blocking join failure (346-350) | `EvalError(format!("minijinja spawn_blocking join: {join_err}"))` — embeds JoinError Display (panic messages can embed values) | extract shared `join_failure_error() -> LanguageError` used by BOTH paths; returns `EvalFailure { class: Runtime, position: None, detail: Some("minijinja render task failed") }` (346, 604); pinned end-to-end by test #8 on the render path (evaluate's call site uses the identical helper — review-confirmed) | panic text = untrusted-derived text; static payload-free detail |
| `evaluate` timeout (351-355) | `EvalError("minijinja execution timeout")` | `EvalFailure { class: Timeout, position: None, detail: Some("minijinja execution timeout") }`; pinned by test #6 | `ExpressionErrorClass::Timeout` doc; mission decision |
| `render` lookup (589) | `map_render_error` | KEEP | — |
| `render` render failure (597) | `map_render_error` | KEEP | — |
| `render` non-UTF-8 output (599) / join (604-606) | legacy, mirror evaluate | same shared helpers as evaluate (`rendered_output`, `join_failure_error`); pinned by tests #8/#9 | same rules |
| `render` timeout (607-610) | `EvalError("minijinja execution timeout")` | same structured target as evaluate; pinned by test #7 (deterministic parked-gate) | same rules |
| compile path S5/S7/parse (141-174, lib.rs Language impl) | `ParseError { expr, reason }` | KEEP — compile path, out of enumerated scope | ParseError is free-form per canon |

`map_render_error` STREAM_REFUSAL arm (272-274): keeps `EvalError` deliberately
(static crate constant, no payload text) — KEEP, documented; changing it is
behavior-identical-only scope creep for zero redaction gain.

## Decisions (mission-mandated)

1. jsonpath invalid-body/coercion → `Conversion`, static details matching
   xpath verbatim (`body is not JSON and cannot be coerced`, `body coercion
   did not produce JSON`).
2. jsonpath oversized input → `Limit`, detail exactly `input exceeds maximum
   allowed size` (xpath's pinned text).
3. jsonpath invalid JSON text → keep `Conversion` ("body is not valid JSON").
4. jsonpath query engine errors → `Runtime`, static detail `jsonpath query
   evaluation failed`; query string and engine Display dropped.
5. minijinja timeout → `EvalFailure { class: Timeout, position: None,
   detail: Some("minijinja execution timeout") }`, both arms (inline evaluate
   + `render`).
6. join → `Runtime` static `minijinja render task failed` via a shared
   `join_failure_error()` helper both arms call; template lookup in evaluate →
   `map_render_error` parity; non-utf8 output → `Conversion` static
   `rendered output is not valid UTF-8` via a shared `rendered_output()`
   helper both paths call. Each arm has a named pinning test in the matrix
   above; the only review-confirmed (not test-triggerable) sites are
   evaluate's template-lookup call (invariant — name comes from the same
   compile) and evaluate's join call site (uses the helper pinned end-to-end
   on the render path). `render` is the standalone compile+render helper of
   `engine.rs`. Boundary note: the `camel-template` component's production
   path is `TemplateSet::render_entry` (`producer.rs:138-146`,
   `template_set.rs:236-279`), which does NOT call `engine::render` — it
   re-renders the compiled set directly and maps its own timeout/join/
   non-UTF-8 failures to `TemplateReloadError::Render`. Those render_entry
   mappings are a different error shape in a different crate; they remain
   UNCHANGED and out of scope for this change.

## Triggerability facts (probed)

- jsonpath coercion-failure arm: `Body::Empty` fails `try_into_json`
  (`body_converter.rs:134-135`, "cannot convert Empty body to Json");
  `Body::Stream` also always fails; `Body::Bytes` with non-UTF-8 or non-JSON
  data fails through the converter (`body_converter.rs:96-105`). Triggerable
  via `extract_json` with a `Body::Empty` body → deterministic test.
- jsonpath coercion-did-not-produce-JSON arm: the converter matrix
  (`body_converter.rs:45-136`) returns `Body::Json` on every successful
  `BodyType::Json` conversion — the arm is defensive and NOT reachable
  through any public `Body`. Plan: extract the match into
  `coerced_body_json(b: Body, max_depth)` and unit-test it directly with a
  synthetic non-Json body. Behavior-identical refactor.
- jsonpath query engine failure: `js_path_process` returns
  `Queried<Vec<_>> = Result<_, JsonPathError>`; `JsonPathError` is publicly
  exported (`jsonpath_rust::parser::errors::JsonPathError`, pinned
  jsonpath-rust 1.0.13) with constructible unit variants
  (`UnexpectedPestOutput`). Plan: extract the map_err closure into
  `map_query_error(JsonPathError) -> LanguageError` and inject the synthetic
  variant in a unit test — the actual mapper is pinned without needing a
  failing engine call.
- minijinja timeout, `render()` path (fully deterministic): `render(source,
  context, limits)` takes a caller-built `minijinja::Value` context — a
  custom `Object` whose render/format parks on a channel holds the
  spawn_blocking worker past the 50 ms wall-clock; the timeout fires while
  the render is parked. Teardown releases the gate so the worker unwinds.
  No race with render completion.
- minijinja timeout, `evaluate()` path (documented calibration, not fully
  race-free): the exchange-built context has no injection seam, so the
  existing CPU fixture applies (lib.rs:787-809, nested `range` loops,
  `fuel: 100_000_000_000`, `execution_timeout_ms: 50`; render runs ~130 ms
  vs the 50 ms budget — a ~2.6× margin). The exact-variant assertion fails
  loudly if the margin ever collapses. Residual worker churn is capped by
  fuel + bounds (suite's documented caveat).
- minijinja join arm, `render()` path (fully deterministic): a gate object
  that PANICS inside its render callback makes the spawn_blocking task
  panic; `join.await` returns `Err(JoinError)` and the changed arm fires.
  `evaluate()`'s join arm has no injection seam, so both join arms share one
  mapping helper (`join_failure_error()`); the render-path test pins the
  helper end-to-end and review confirms evaluate's call site uses it.
- minijinja non-UTF-8 output arm: internal invariant (minijinja emits
  UTF-8), unreachable end-to-end. Plan: extract `rendered_output(buf:
  Vec<u8>) -> Result<String, LanguageError>` shared by both paths and
  unit-test it with invalid bytes (`0xFF`).
- minijinja evaluate template-lookup arm: lookup cannot fail (the name is
  the hash of the source compiled into the same env). The changed arm routes
  through the existing `map_render_error`; a unit test pins
  `map_render_error(&Error::new(ErrorKind::TemplateNotFound, ...))` →
  `EvalFailure { Runtime, None, Some("template not found") }` (kind Display
  verified in minijinja 3.1.0 `errors.rs:152`).

## Test matrix — every changed arm pinned (class + exact static detail)

jsonpath (all in `src/lib.rs` `mod tests` — jsonpath has no `tests/` dir;
unit tests under src avoid a new AGENTS.md lane row, per mission):

| # | Changed arm | Test | Mechanism |
|---|---|---|---|
| 1 | Text oversized → Limit | `oversized_text_body_maps_to_limit_class` (replaces `oversized_input_is_rejected`'s is_err) | end-to-end `evaluate` with `max_input_bytes: Some(100)`, 200-byte body; exact variant + no size numbers/body sentinel in Display |
| 2 | Text invalid JSON → Conversion | existing `jsonpath_invalid_body_error_is_conversion_class_no_snippet` (stays) | end-to-end, sentinel-leak assertion |
| 3 | coercion failure → Conversion | `non_coercible_body_maps_to_conversion_class` | end-to-end `extract_json`/`evaluate` with `Body::Empty`; exact variant + no converter text |
| 4 | coercion-not-JSON → Conversion | `coerced_non_json_body_maps_to_conversion_class` | direct `coerced_body_json(Body::Text("x"), 64)` (defensive arm) |
| 5 | query engine → Runtime static | `query_engine_error_maps_to_runtime_static` | direct `map_query_error(JsonPathError::UnexpectedPestOutput)` (injected provider error) |

minijinja (ALL new tests in a `#[cfg(test)] mod tests` child module at the
bottom of `src/engine.rs` — the private helpers `map_render_error`,
`join_failure_error`, and `rendered_output` are not visible to lib.rs test
modules, and both helpers stay private; the engine module is the single home
for its behavior tests, lane row exists):

| # | Changed arm | Test | Mechanism |
|---|---|---|---|
| 6 | evaluate timeout → Timeout | `evaluate_timeout_maps_to_structured_timeout_class` | CPU fixture (calibration above); exact variant |
| 7 | render timeout → Timeout | `render_timeout_maps_to_structured_timeout_class` | parked gate object context; deterministic; release on teardown |
| 8 | render join → Runtime static | `render_join_failure_maps_to_runtime_static` | panicking gate object → `Err(JoinError)` end-to-end; also pins the shared `join_failure_error()` helper used by evaluate's arm |
| 9 | non-UTF-8 output (both paths) → Conversion static | `non_utf8_output_maps_to_conversion_static` | direct `rendered_output(vec![0xFF])` on the shared helper both arms call |
| 10 | evaluate template lookup → Runtime static (via map_render_error) | `template_lookup_error_maps_via_render_error_mapping` | direct `map_render_error(&Error::new(ErrorKind::TemplateNotFound, "x"))`; pins what the changed arm now produces (lookup itself untriggerable — invariant, noted) |

Existing `timeout_test::timeout_fires_on_cpu_bound_render` keeps passing
(its `msg.contains("timeout")` holds under the structured Display
`evaluation failure: timeout: minijinja execution timeout`).
`tests/exact_diagnostics.rs` (7 tests) pins `map_render_error` outputs that
this change does not alter — stays green.

Baseline (before) counts: jsonpath 31 lib tests; minijinja 71 lib + 7
exact_diagnostics + 4 missing_value_semantics = 82 (total 113, 0 failed).
After-count deltas recorded at implementation time in the task evidence.

## Spec decision (state which)

A requirement already pins these semantics for xpath ("Evaluation errors carry
typed diagnostics"). Delta: MODIFY that requirement in
`specs/language-value-boundary/spec.md` — add jsonpath + minijinja
classification sentences (same sentence pattern as the xpath one) and three
scenarios (jsonpath size → limit with exact payload; jsonpath coercion →
conversion with exact payload; minijinja timeout → timeout class). No new
capability/requirement — minimal delta under the matching spec. `skip_specs`
NOT set.

## Affected crates

- `camel-language-jsonpath`: error-mapping swaps + extracted
  `coerced_body_json` helper + tests (src only).
- `camel-language-minijinja`: `engine.rs` error-mapping swaps + engine.rs
  `#[cfg(test)]` child-module tests (all new tests in engine.rs per the
  test matrix; `lib.rs` untouched).

## Architecture boundaries

Languages layer only. `ExpressionErrorClass`/`LanguageError` are existing
camel-api / camel-language-api types — no API surface changes; consumers
(`to_expression_failed`, metrics, spans) already handle `EvalFailure` (xpath
proves the path end-to-end). No DSL/component/config changes.
