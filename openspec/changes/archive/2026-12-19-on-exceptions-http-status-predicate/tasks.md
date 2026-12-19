# Tasks: on-exceptions-http-status-predicate

Single phase. Tasks 1.1-1.3 implement the camel-dsl predicate end to end; task 2.1 updates docs. Order matters: 1.1 → 1.2 → 1.3 → 2.1.

## camel-dsl

### Task 1.1: status_range field on the clause AST + model + conversion + schema/TS regen

**Files:**
- `crates/camel-dsl/src/route_ast.rs` (modified)
- `crates/camel-dsl/src/model.rs` (modified)
- `crates/camel-dsl/src/yaml.rs` (modified)
- `crates/camel-dsl/src/compile.rs` (modified — test-module struct literals only)
- `crates/camel-dsl/src/transacted_validation.rs` (modified — test struct literal only)
- `schemas/dsl/route-schema.json` (modified, generated)
- `crates/camel-lint/schema/route-schema.json` (modified, generated)
- `schemas/ts/RouteDslOnException.ts` (modified, generated)

**Steps:**
1. In `RouteDslOnException` (route_ast.rs:415), add after `message_contains`:
   ```rust
   /// Inclusive HTTP status range the clause matches: `"LO-HI"` (for example
   /// `"400-499"`) or a single status (`"503"`). Matches only
   /// `CamelError::HttpOperationFailed` whose `status_code` is inside the
   /// range; reads the primary error, so a cleanup carry is transparent.
   #[serde(default)]
   pub status_range: Option<String>,
   ```
   The struct already derives `schemars::JsonSchema` + `ts_rs::TS` under `feature = "schema"` — no derive change.
2. In `DeclarativeOnException` (model.rs:244), add the same field after `message_contains` with a matching doc comment (`pub status_range: Option<String>`).
3. In the error-handler arm of `route_step_to_declarative_step` (yaml.rs:544), pass it through: `status_range: clause.status_range,`.
4. Mechanically add `status_range: None,` to EVERY exhaustive `DeclarativeOnException` struct literal — `DeclarativeOnException` has no `Default` derive, so ~38 construction sites break compilation otherwise: the `#[cfg(test)] mod tests` literals in compile.rs (~37 sites, lines ~3067-5871) and the test literal in transacted_validation.rs:802. Do NOT add a `Default` derive or `..Default::default()` — keep the diff mechanical (`status_range: None,` one-liners). `RouteDslOnException` literals are NOT affected (serde `#[serde(default)]`).
5. Run `cargo xtask schema` in the worktree to regenerate `schemas/dsl/route-schema.json`, the lint-crate copy, and `schemas/ts/RouteDslOnException.ts`; commit all three generated files.

**Tests:**
- None in this task — the test file `tests/on_exception_status_range_tests.rs` is created in Task 1.3, which owns `yaml_loads_status_range_field`. This task's verification is compile + existing-suite-green + schema check (below).

**Acceptance:**
- `cargo build -p camel-dsl` exits 0
- `cargo test -p camel-dsl --lib` exits 0 (AFTER step 4's literal updates — before them it fails with missing-field errors; that intermediate state must not be reported as done)
- `cargo xtask schema --check` exits 0
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0
- `cargo fmt --check --all` exits 0

- [x] 1.1

### Task 1.2: lowering — range parse, gate extension, matcher conjunct, unit tests

**Files:**
- `crates/camel-dsl/src/compile.rs` (modified)

**Steps:**
1. Add a private helper near `exception_kind_matches` (compile.rs:1377):
   ```rust
   fn parse_status_range(raw: &str) -> Result<(u16, u16), CamelError>
   ```
   Trim the whole input; if empty → error. Split on `'-'`: one part → single status (lo = hi); two parts → lo, hi; any other arity → error. Trim each part; each part must be all ASCII decimal digits with no sign (`part.bytes().all(|b| b.is_ascii_digit())`, non-empty) — parse with `u16::from_str`, mapping a `from_str` overflow failure (`"99999"`) to the SAME `RouteError` shape as any other invalid form. Reject: non-numeric or signed part, parse overflow, `lo > hi`, or any bound outside `100..=599`. Every error is `CamelError::RouteError` whose message starts with `` "error_handler.on_exceptions: invalid `status_range`" ``, includes the raw input in quotes, and states the accepted grammar (`"LO-HI"` inclusive, single status, 100-599).
2. In `compile_error_handler_with`'s per-clause loop: extend the empty-clause gate (compile.rs:1044) to `clause.kind.is_none() && clause.message_contains.is_none() && clause.code.is_none() && clause.status_range.is_none()` and update the message to "...must set `code`, `kind`, `message_contains` or `status_range`...".
3. Still in the loop, before the `config.on_exception` closure: if `clause.status_range` is `Some(raw)`, call `parse_status_range(raw)?` and bind the resulting `(lo, hi)` — parse errors fail the route at load, before any policy exists.
4. Extend the matcher closure with a fourth conjunct, mirroring `code_ok`/`kind_ok`/`message_ok` (the closure already captures simple values; capture the `(u16, u16)`):
   ```rust
   let status_ok = status_range
       .is_none_or(|(lo, hi)| matches!(primary, CamelError::HttpOperationFailed { status_code, .. } if lo <= *status_code && *status_code <= hi));
   // return: code_ok && kind_ok && message_ok && status_ok
   ```
   `primary` is the existing `e.primary()` binding — no new unwrapping. Do not touch `exception_kind_matches`, error variants, or exchange headers.
5. Add the unit tests below in the existing `#[cfg(test)] mod tests` (harness precedent: `test_compile_error_handler_on_exceptions_order_preserved` at compile.rs:3062 builds `DeclarativeErrorHandler` → `compile_error_handler(...)` → inspects `config.policies`; predicate assertions call `(config.policies[0].matches)(&err)`).

**Tests:**
- `status_range_parses_bounds_single_and_trimmed`: setup — none → action — call `parse_status_range("400-499")`, `parse_status_range("503")`, `parse_status_range(" 400 - 499 ")` → assert — results are `Ok((400, 499))`, `Ok((503, 503))`, `Ok((400, 499))`. Command: `cargo test -p camel-dsl --lib status_range_parses_bounds_single_and_trimmed`. Expected: passes after implementation, fails to compile before.
- `status_range_rejects_invalid_forms_naming_the_field`: setup — none → action — call `parse_status_range` on `""`, `"4xx"`, `"+400"`, `"-400"`, `"400-"`, `"400-499-500"`, `"499-400"`, `"99-100"`, `"600-699"`, `"99999"` → assert — every call returns `Err(CamelError::RouteError(msg))` where `msg` contains "`status_range`" and the rejected input text. Command: `cargo test -p camel-dsl --lib status_range_rejects_invalid_forms_naming_the_field`. Expected: passes after implementation.
- `status_range_conjunct_matches_only_http_in_range`: setup — `compile_error_handler(DeclarativeErrorHandler { on_exceptions: Some(vec![clause with only status_range "400-499", handled: Some(true)]), ..log-only defaults })` → action — call `(config.policies[0].matches)(&e)` for: `HttpOperationFailed { status_code: 404, .. }` (build with `method: "GET".into(), url: "http://x".into(), status_text: "Not Found".into(), response_body: None`), `status_code: 500`, `CamelError::Business { code: "X".into(), kind: "test".into(), message: "m".into(), data: None }` (all four fields explicit — the variant has no `Default`; construction precedent compile.rs:3743-3748), `CamelError::ProcessorError("boom".into())` → assert — 404 → `true`; 500 → `false`; Business → `false`; ProcessorError → `false`. Command: `cargo test -p camel-dsl --lib status_range_conjunct_matches_only_http_in_range`. Expected: passes after implementation.
- `status_range_conjunct_matches_wrapped_error_through_primary`: setup — same compiled clause → action — build `CamelError::WithCleanup { primary: Box::new(HttpOperationFailed 404), cleanup: TransactionError::RollbackUncertain { datasource: "pg".into() }, outcome: TransactionOutcome::Committed }` (construction precedent: `crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs:2481`) and call the predicate → assert — `true`; and the same wrapped around a `status_code: 500` primary → `false`. Command: `cargo test -p camel-dsl --lib status_range_conjunct_matches_wrapped_error_through_primary`. Expected: passes after implementation.
- `status_only_clause_passes_the_empty_clause_gate`: setup — clause with ONLY `status_range: Some("400-499".into())` → action — `compile_error_handler(...)` → assert — `Ok(config)` with `config.policies.len() == 1` (the extended gate accepts a status-only clause). Command: `cargo test -p camel-dsl --lib status_only_clause_passes_the_empty_clause_gate`. Expected: passes after implementation.
- `code_plus_status_range_clause_never_matches_http`: setup — clause `{code: Some("ORDER_NOT_FOUND"), status_range: Some("400-499")}` → action — call its predicate with `HttpOperationFailed 404` → assert — `false` (the `code` conjunct requires a `Business` error, so the conjunction can never hold). Command: `cargo test -p camel-dsl --lib code_plus_status_range_clause_never_matches_http`. Expected: passes after implementation.
- Existing gate test still green: the "must set code, kind or message_contains" assertion (if any test asserts that exact string) must be updated to the extended message — run `cargo test -p camel-dsl --lib` and fix any message assertion it breaks. Command: `cargo test -p camel-dsl --lib`. Expected: all pass.

**Acceptance:**
- `cargo test -p camel-dsl --lib` exits 0
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0
- `cargo fmt --check --all` exits 0
- no `unwrap()` introduced (`cargo xtask lint-unwrap` exits 0)

- [x] 1.2

### Task 1.3: engine-level route tests through CamelContext

**Files:**
- `crates/camel-dsl/tests/on_exception_status_range_tests.rs` (new)

**Steps:**
1. Create the file modeled on `crates/camel-dsl/tests/on_exception_code_tests.rs` (reuse its harness shape verbatim: `yaml_route` formatter, `run(...)` with `CamelContext` + `DirectComponent` + `MockComponent`, `failing_route` helper returning `RouteDefinition::new(from, [BuilderStep::Processor(OpaqueProcessor(...))])` that always fails with a cloned `CamelError`, `assert_absorbed`). Extend the harness with a `http_fail_route(from, status_code: u16)` convenience that builds `CamelError::HttpOperationFailed { method: "GET".into(), url: "http://svc".into(), status_code, status_text: "err".into(), response_body: None }`.
2. For continuation observability use a main route whose body is `- to: direct:fail` followed by `- to: direct:marker`, where `direct:fail` is a `failing_route`/`http_fail_route` and `direct:marker` is a route whose single processor sets `exchange.input.body = Body::Bytes(Bytes::from_static(b"resumed"))` (`Body` has no `from_static`; import `camel_api::{Body, ...}` and `bytes::Bytes` — already a dev-dependency, precedent `tests/rest_negotiation_e2e.rs:440`). A `continued: true` clause lets the route resume → final body is `resumed`; a `handled: true` clause absorbs without resuming → body is NOT `resumed` and `exchange.error` is `None`; no match → `run(...)` returns `Err`.
3. Implement the tests listed below. Every route YAML uses the clause slot indentation of the precedent file.
4. First test in the file: `yaml_loads_status_range_field` (owned here; Task 1.1's acceptance relied on the crate compiling, not on this file existing).

**Tests:**
- `yaml_loads_status_range_field`: setup — a minimal YAML route whose clause is `{status_range: "400-499", handled: true}` → action — `camel_dsl::parse_yaml(&yaml)` → assert — the returned `Vec<RouteDefinition>` is non-empty (the field is accepted, not rejected by `deny_unknown_fields`). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests yaml_loads_status_range_field`. Expected: passes after Tasks 1.1+1.2.
- `range_clause_continues_on_4xx_and_absorbs_503_in_second_clause`: setup — YAML route `on_exceptions: [{status_range: "400-499", continued: true}, {status_range: "500-599", handled: true}]`, body `to: direct:fail` + `to: direct:marker` → action — run with 404 (fail route raises HttpOperationFailed 404), then a second run with 503 → assert — 404 run: `Ok`, `exchange.error` is `None`, body is `resumed`; 503 run: `Ok`, `exchange.error` is `None`, body is NOT `resumed`. Command: `cargo test -p camel-dsl --test on_exception_status_range_tests range_clause_continues_on_4xx_and_absorbs_503_in_second_clause`. Expected: passes after Tasks 1.1+1.2.
- `range_endpoints_are_inclusive`: setup — route with single clause `{status_range: "400-499", handled: true}` and body `to: direct:fail` → action — run with status_code 400, then 499, then 500 → assert — 400 and 499: `Ok` + absorbed; 500: `Err` (propagates unmatched). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests range_endpoints_are_inclusive`. Expected: passes after 1.1+1.2.
- `wrapped_404_matches_through_primary`: setup — clause `{status_range: "400-499", handled: true}`; fail route raises `CamelError::WithCleanup { primary: Box::new(HttpOperationFailed 404), cleanup: TransactionError::RollbackUncertain { datasource: "pg".into() }, outcome: TransactionOutcome::Committed }` (construction precedent: `crates/camel-core/src/lifecycle/adapters/route_compiler_tests.rs:2481`) → action — run → assert — `Ok` + absorbed (matching reads the primary). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests wrapped_404_matches_through_primary`. Expected: passes after 1.1+1.2.
- `non_http_errors_propagate_unmatched`: setup — clause `{status_range: "400-499", handled: true}` → action — run with a `Business { code: "X".into(), kind: "test".into(), message: "m".into(), data: None }` fail route, then a `ProcessorError("boom")` fail route → assert — both return `Err` carrying the original error variant (Business code `X` / ProcessorError `boom`). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests non_http_errors_propagate_unmatched`. Expected: passes after 1.1+1.2.
- `status_range_ands_with_kind_and_message_contains`: setup — clause `{kind: "HttpOperationFailed", message_contains: "err", status_range: "500-599", handled: true}` → action — run 502 (status_text `err` → matches), then 502 with a clause variant using `message_contains: "nope"` (no match), then 404 against the original clause (status conjunct fails) → assert — first: `Ok` + absorbed; second and third: `Err`. Command: `cargo test -p camel-dsl --test on_exception_status_range_tests status_range_ands_with_kind_and_message_contains`. Expected: passes after 1.1+1.2.
- `code_plus_status_range_clause_never_matches_http_route_level`: setup — clause `{code: "ORDER_NOT_FOUND", status_range: "400-499", handled: true}` → action — run with HttpOperationFailed 404 → assert — `Err` (propagates unmatched). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests code_plus_status_range_clause_never_matches_http_route_level`. Expected: passes after 1.1+1.2.
- `wildcard_still_catches_io_after_ranged_clause`: setup — `on_exceptions: [{status_range: "400-499", continued: true}, {kind: "*", handled: true}]`, body `to: direct:fail` + `to: direct:marker` → action — run 404, then run with an `Io("disk")` fail route → assert — 404: `Ok` with body `resumed` (ranged clause first); Io: `Ok` + absorbed with body NOT `resumed` (wildcard). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests wildcard_still_catches_io_after_ranged_clause`. Expected: passes after 1.1+1.2.
- `single_status_503_clause`: setup — clause `{status_range: "503", handled: true}` → action — run 503, then run 500 → assert — 503 absorbed; 500 propagates `Err`. Command: `cargo test -p camel-dsl --test on_exception_status_range_tests single_status_503_clause`. Expected: passes after 1.1+1.2.
- `invalid_status_range_rejected_at_load_yaml`: setup — for each of `""`, `"4xx"`, `"+400"`, `"400-"`, `"400-499-500"`, `"499-400"`, `"600-699"`, `"99999"` build a YAML route whose clause sets `status_range` to that value → action — `camel_dsl::parse_yaml(&yaml)` → assert — every call returns `Err(CamelError::RouteError(msg))` (typed variant, matched with a guard binding `msg`), where the display string contains the `YAML DSL error:` prefix, the literal field name `status_range`, and the QUOTED rejected value — for the empty input assert the quoted-empty form `""` appears (a bare `contains("")` proves nothing). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests invalid_status_range_rejected_at_load_yaml`. Expected: passes after 1.1+1.2.
- `invalid_status_range_rejected_at_load_json`: setup — the same eight values in a JSON route (`{"routes":[{"id":"r","from":"direct:start","error_handler":{"on_exceptions":[{"status_range":"<value>","handled":true}]}}]}`) → action — `camel_dsl::parse_json(&json)` → assert — every call returns `Err(CamelError::RouteError(msg))` whose display contains the `JSON DSL error:` prefix, `status_range`, and the quoted rejected value (same strings rejected as YAML; each format keeps its own prefix — do not assert YAML's prefix on JSON errors or vice versa). Command: `cargo test -p camel-dsl --test on_exception_status_range_tests invalid_status_range_rejected_at_load_json`. Expected: passes after 1.1+1.2.

**Acceptance:**
- `cargo test -p camel-dsl --test on_exception_status_range_tests` exits 0 (all eleven tests, incl. `yaml_loads_status_range_field`)
- `cargo test -p camel-dsl` exits 0 (whole crate, incl. existing on_exception suites)
- `cargo clippy -p camel-dsl --all-targets -- -D warnings` exits 0
- `cargo fmt --check --all` exits 0

- [x] 1.3

## docs + examples

### Task 2.1: concept + YAML reference docs for the status_range predicate (example source-included, drift-proof)

**Files:**
- `examples/error-handling/routes.yaml` (new — anchored YAML route block; the file does not exist yet, error-handling.md currently includes only `src/main.rs` anchors)
- `docs/src/concepts/error-handling.md` (modified)
- `docs/src/yaml-dsl/route-level-config.md` (modified)
- `crates/camel-dsl/tests/documentation_examples.rs` (modified)

**Steps:**
1. Create `examples/error-handling/routes.yaml` with the predicate example wrapped in anchors (format precedent: `examples/credential-sources/routes.yaml`):
   ```yaml
   # ANCHOR: http-status-predicate
   routes:
     - id: "http-triage"
       from: "direct:http-triage"
       error_handler:
         on_exceptions:
           - status_range: "400-499"
             handled: true
           - status_range: "500-599"
             handled_by: "direct:server-fault"
       steps:
         - to: "http://svc/api"
     - id: "server-fault"
       from: "direct:server-fault"
       steps:
         - set_header:
             key: "fault-class"
             value: "server-fault"
   # ANCHOR_END: http-status-predicate
   ```
2. In `docs/src/concepts/error-handling.md`, replace the copied YAML example (the `http-classify` + `classify` choice-on-header delegate, lines ~283-310) with `{{#include ../../../examples/error-handling/routes.yaml:http-status-predicate}}` (include precedent: error-handling.md:134 already includes from `examples/error-handling/`). Keep a short paragraph: predicate-first HTTP triage (client-fault clause handled, server-fault clause delegated); the classifier delegate route with a `choice` over `CamelHttpResponseCode` remains the legacy alternative for outcomes the predicate cannot express (it sees only the typed status, not the body).
3. In the same file, in the on_exceptions clause field enumeration around line 218, add `status_range` to the field list with its semantics: inclusive `"LO-HI"` or single status, matches only `HttpOperationFailed` by the typed `status_code` of the primary error (cleanup carry transparent), ANDs with the other fields, invalid ranges rejected at load. Add one sentence after the `CamelHttpResponseCode` guidance (lines ~34-39): on_exceptions status matching reads the typed `status_code` — never the message — consistent with the cleanup-carry rule.
4. In `docs/src/yaml-dsl/route-level-config.md`, "OnException clause" field table, add the row: `status_range | string | no | Inclusive HTTP status range `"LO-HI"` or single status (`"503"`); matches only `HttpOperationFailed` in range (100-599, rejected at load otherwise)`.
5. Add the drift gate to `crates/camel-dsl/tests/documentation_examples.rs` (the file docs CI runs — `.github/workflows/docs.yml:74`; it reads actual example sources): a new `#[test] fn http_status_predicate_example_parses()` reading `examples/error-handling/routes.yaml` via `PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/error-handling/routes.yaml")` and asserting `camel_dsl::parse_yaml(&yaml)` returns `Ok(routes)` with `routes.len() == 2` and route ids `http-triage` + `server-fault` (precedent: `guide_yaml_route_uses_the_real_parser` at the top of that file).

**Tests:**
- `http_status_predicate_example_parses`: setup — the new `examples/error-handling/routes.yaml` exists → action — read + `camel_dsl::parse_yaml` → assert — 2 routes, ids `http-triage` and `server-fault`. Command: `cargo test -p camel-dsl --test documentation_examples http_status_predicate_example_parses`. Expected: passes after step 1; fails if the example YAML drifts from the grammar (the docs include the same file, so doc and code cannot diverge silently).
- `mdbook-build` (sanity — the new include resolves): run `cd docs && mdbook build` → assert — exit 0 and the rendered page contains the included route id `http-triage`. Command: `cd docs && mdbook build && grep -c "http-triage" book/concepts/error-handling.html`. Expected: passes; a broken include path or unknown anchor fails the build.

**Acceptance:**
- `cd docs && mdbook build` exits 0 and `book/concepts/error-handling.html` contains `http-triage`
- `cargo test -p camel-dsl --test documentation_examples` exits 0
- `cargo test -p camel-dsl --test on_exception_status_range_tests` still exits 0
- no Spanish/other-language prose introduced (canonical language is English)

- [x] 2.1
