# Tasks: camel-test-expect-failure

<!--
Single-phase change (design.md records no `## Phases` section).
Spec bless: e_gpt BLESS at sha256:497580a05b1f1580c8f82e8d8d209754f4dcec55f8b36794159e4ccb4b62d7d5
(round 3, session ses_d7510bb2bffeB3qP2BA03y3ibm).
-->

## camel-cli test command

### Task 1.1: Document model, parse validation, and parse tests for `expectFailure`

**Files:**
- `crates/camel-cli/src/commands/test/document.rs` (modified)
- `crates/camel-cli/src/commands/test/document_error.rs` (modified)
- `crates/camel-cli/src/commands/test/document_parse.rs` (modified)
- `crates/camel-cli/src/commands/test/document_tests.rs` (modified)
- `crates/camel-cli/src/commands/test/document_tests/expect_failure.rs` (new)

**Steps:**
1. In `document_error.rs` add variant `InvalidExpectFailure(String)` to
   `TestDocError` (doc comment: an `expectFailure` declaration failed
   validation; the message carries the precise reason verbatim) and a
   `Display` arm `Self::InvalidExpectFailure(msg) => write!(f, "{msg}")`
   (same pattern as `InvalidBeans`).
2. In `document.rs` add the sentinel
   `const EXPECT_FAILURE_SENTINEL: &str = "invalid expectFailure: ";` next
   to `MATCHER_SENTINEL`, and the struct
   `pub struct ExpectFailureDoc { pub message: Option<BodyMatcher> }`
   with `#[derive(Debug)]`. Add field to `TestDocument` after `sequence`:
   `#[serde(default, deserialize_with = "deserialize_expect_failure")]
   pub expect_failure: Option<ExpectFailureDoc>,` with a doc comment
   stating the assertion (see design.md §Schema) and that the verdict is
   decided at delivery time.
3. Implement `fn deserialize_expect_failure<'de, D>(deserializer: D) ->
   Result<Option<ExpectFailureDoc>, D::Error>`: deserialize
   `serde_json::Value`; `Null` → `Err(D::Error::custom(format!(
   "{EXPECT_FAILURE_SENTINEL}must be an empty mapping or an object with an
   optional `message` field")))`; non-object (string/array/number/bool) →
   same sentinel message; object → reject any key other than `message`
   through the same sentinel naming the offending key(s), and map
   `message`: explicit `Value::Null` → sentinel message `` `message`
   takes a matcher; null is not a matcher ``, otherwise
   `parse_body_entry(value, "expectFailure.message")` (the strict
   body-entry grammar already in `document.rs`), wrapping its
   `TestDocError` with the matcher sentinel so `classify_yaml_error`
   reconstructs `InvalidMatcher`. Absent field → `Ok(None)` via
   `#[serde(default)]` (the deserializer is only reached for a present
   value).
4. In `document_parse.rs` `classify_yaml_error`, add a branch BEFORE the
   matcher branch: split on `EXPECT_FAILURE_SENTINEL`, cut a trailing
   ` at line ` suffix like the matcher branch, produce
   `TestDocError::InvalidExpectFailure`. (`MATCHER_SENTINEL` stays later
   so `expectFailure.message` grammar errors still classify as
   `InvalidMatcher`.) Re-export the constant from `document.rs` with the
   same visibility pattern as `MATCHER_SENTINEL`.
5. In `parse_test_document` validation: extend check (b) to
   `if doc.expects.is_empty() && !any_expect_reply &&
   doc.expect_failure.is_none() { return Err(TestDocError::ExpectsEmpty);
   }`. Immediately after, add the conflict block (new step (b.5), before
   the `mock:` scheme loop), guarded by
   `let expect_failure = doc.expect_failure.is_some();`:
   - `expect_failure && !doc.expects.is_empty()` →
     `InvalidExpectFailure("expectFailure and expects are mutually
     exclusive; a document declaring expectFailure must not declare
     expects".to_string())`
   - `expect_failure && doc.sequence.is_some()` →
     `InvalidExpectFailure("expectFailure and sequence are mutually
     exclusive".to_string())`
   - `expect_failure && any_expect_reply` →
     `InvalidExpectFailure("expectFailure and expectReply are mutually
     exclusive; remove the input reply expectations".to_string())`
   - `expect_failure && doc.inputs.is_empty()` →
     `InvalidExpectFailure("expectFailure requires at least one input;
     nothing can fail without a delivery".to_string())`
   Also update `parse_test_document`'s validation-order doc comment: check
   (b) gains the `expectFailure` escape and the new block is documented as
   (b.5) before the `mock:` scheme loop. Also update the `ExpectsEmpty`
   Display arm in `document_error.rs` to name both escapes: "expects must
   declare at least one mock: endpoint unless an input declares
   expectReply or the document declares expectFailure" (the MODIFIED
   "empty expects rejected" scenario requires the message to name both).
6. Add `document_tests/expect_failure.rs` with the module header `use
   super::*;` (the `document_tests` hub is a sibling of `document` under
   `test`, so — like every existing submodule, e.g. `beans.rs`,
   `reply.rs` — the grandchild resolves `document` items through the
   hub's own `use super::document::*;`) plus the same `err_of`-style
   helper copied from `document_tests.rs`, and register `mod
   expect_failure;` in the `document_tests.rs` hub.
7. Run `cargo fmt -p camel-cli`, then the tests below, then
   `cargo clippy -p camel-cli --all-targets -- -D warnings`; fix findings.

**Tests:** (all in `document_tests/expect_failure.rs` unless noted; base
document template — inline `routes` with one `direct:start` → `mock:out`
route, `inputs: [{to: "direct:start", body: "x"}]`; command for every
case: `cargo test -p camel-cli --lib expect_failure`; expected: all fail
to compile/red before step 2 lands the field, pass after)
- `expect_failure_bare_empty_mapping_parses`: base doc +
  `expectFailure: {}` → `parse_test_document` is Ok;
  `doc.expect_failure.is_some()` and `.message.is_none()`.
- `expect_failure_bare_string_message_parses`: `expectFailure:
  {message: "boom"}` → Ok, message is `BodyMatcher::Equals(Body::Text("boom"))`
  (match, don't debug-print).
- `expect_failure_regex_message_parses`: `expectFailure: {message:
  {regex: "fail bean [a-z]+"}}` → Ok, message is `BodyMatcher::Regex(_)`.
- `expect_failure_admits_empty_expects`: base doc + `expects: {}` +
  `expectFailure: {}` → Ok (the (b) escape).
- `expect_failure_null_rejected`: `expectFailure:` (null) → Err
  `TestDocError::InvalidExpectFailure`, message contains "empty mapping".
- `expect_failure_non_mapping_rejected`: `expectFailure: boom` → Err
  `InvalidExpectFailure`, message contains "empty mapping".
- `expect_failure_unknown_key_rejected`: `expectFailure: {msg: "x"}` →
  Err `InvalidExpectFailure` naming `msg` and `message`.
- `expect_failure_message_null_rejected`: `expectFailure: {message: null}`
  → Err `InvalidExpectFailure` containing "takes a matcher".
- `expect_failure_message_unknown_key_rejected`: `expectFailure:
  {message: {foo: 1}}` → Err `TestDocError::InvalidMatcher`, message
  contains "expectFailure.message" and "unknown matcher key".
- `expect_failure_message_multi_key_rejected`: `expectFailure: {message:
  {equals: "a", regex: "b"}}` → Err `InvalidMatcher` (strict grammar:
  matcher map must have exactly one key).
- `expect_failure_invalid_regex_rejected`: `expectFailure: {message:
  {regex: "(["}}` → Err `InvalidMatcher` containing "invalid regex".
- `expect_failure_with_expects_rejected`: base doc with `expects:
  {mock:out: {count: 1}}` + `expectFailure: {}` → Err
  `InvalidExpectFailure` containing "mutually exclusive".
- `expect_failure_with_sequence_rejected`: base doc + `sequence:
  [mock:a, mock:b]` + `expectFailure: {}` → Err `InvalidExpectFailure`
  containing "sequence".
- `expect_failure_with_expect_reply_rejected`: input with
  `expectReply: {body: "x"}` + `expectFailure: {}` (no `expects`) → Err
  `InvalidExpectFailure` containing "expectReply".
- `expect_failure_without_inputs_rejected`: routes + `expectFailure: {}`
  and no `inputs` → Err `InvalidExpectFailure` containing "at least one
  input".
- `scenario_document_with_expect_failure_rejected`: write the YAML (a
  `scenario:` section plus `expectFailure: {}`) to a temp `*.test.yaml`
  file (the scenario parser re-reads the document from its path, so a
  synthetic path without a file on disk fails with a read error, not the
  unknown-field rejection), then call the `document::parse_document`
  re-export (`crate::commands::test::document::parse_document(path,
  &text)`) → Err, rendered message contains "expectFailure" (the
  scenario parser's unknown-field rejection).

**Acceptance:**
- `cargo test -p camel-cli --lib expect_failure` exits 0 with all 16 tests.
- `cargo test -p camel-cli --lib document_tests` exits 0 (no parse
  regressions in beans/intercepts/parsing/reply/repositories/schema).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-cli` exits 0.
- No `unwrap()`/`expect(` added outside `#[cfg(test)]` (verified by
  reading the diff; `cargo xtask lint-unwrap` runs in the final sweep).

- [x] 1.1

### Task 1.2: Runner eligibility, delivery-time verdict, declared label, and unit tests

**Files:**
- `crates/camel-cli/src/commands/test/runner.rs` (modified)
- `crates/camel-cli/src/commands/test/declared.rs` (modified)
- `crates/camel-cli/src/commands/test.rs` (modified — driver PASS arm,
  step 7)
- `crates/camel-cli/src/commands/test/scenario.rs` (modified —
  `EndpointResult` construction sites only, step 5)
- `crates/camel-cli/src/commands/test/runner_tests.rs` (modified)
- `crates/camel-cli/src/commands/test/declared_tests.rs` (modified)
- Plus every remaining `EndpointResult {` construction site per step 5:
  `junit.rs`, `driver_tests.rs`, `scenario_tests.rs` (all inside
  `#[cfg(test)]`).

**Steps:**
1. In `runner.rs` add `use camel_api::CamelError;` and the pure
   predicate (doc comment: eligibility is decided by error class via
   `primary()`, per the error-taxonomy canon — `primary()` skips every
   `WithCleanup` carry; matching applies to the full rendered `Display`):
   ```rust
   fn is_eligible_route_failure(err: &CamelError) -> bool {
       !matches!(
           err.primary(),
           CamelError::EndpointCreationFailed(_)
               | CamelError::EndpointCreationFailedWithSource(..)
               | CamelError::ComponentNotFound(_)
               | CamelError::InvalidUri(_)
               | CamelError::Config(_)
               | CamelError::ConfigValidation(_)
               | CamelError::ConsumerStopping
               | CamelError::ChannelClosed
       )
   }
   ```
   (Verify the exact variant names/arities against
   `crates/camel-api/src/error.rs`; `ConfigValidation(ConfigValidationError)`
   classifies as "config" alongside `Config(_)` — both are authoring
   faults. `WithCleanup` carries `primary: Box<CamelError>` so `primary()`
   resolves nested carries.)
2. Change `deliver_input` to return typed failures: new enum
   `enum DeliveryError { /// endpoint/producer creation, retry-exhausted
   startup race, direct-component absence — always document errors
   Harness(String), /// the pipeline surfaced this error — eligibility
   decides Route(CamelError) }` and return `Result<Exchange,
   DeliveryError>`. The component/endpoint/producer creation sites map to
   `Harness(<today's exact message>)`; the single dispatch `Err(e)` return
   site (one arm, distinguished by the already-computed
   `is_direct_startup_race` flag) maps to `Harness(format!("input to {}
   failed: {e}", input.to))` when the startup-race retry deadline is
   exhausted, otherwise `Route(e)`. Keep every other behavior (retry loop,
   sleeps) identical.
3. In `run_phases` step (d), replace the error arm: match the
   `DeliveryError`:
   - `Harness(msg)` → today's doc-error return (doc_error: `Some(msg)`,
     empty rows).
   - `Route(e)` when `doc.expect_failure.is_none()` → doc-error return
     with `Some(format!("input to {} failed: {e}", input.to))` (byte
     -identical to today's text).
   - `Route(e)` when declared and `!is_eligible_route_failure(&e)` →
     doc-error return with the same formatted message (harness/authoring
     faults stay exit-2 even under `expectFailure`).
   - `Route(e)` declared and eligible → build the row via
     `evaluate_failure_expectation(expect, &e.to_string())` (step 4) and
     return `TestDocResult { endpoint_results: vec![row], doc_error:
     None }` — remaining inputs are not delivered, settle/evaluate are
     skipped.
4. Add `fn evaluate_failure_expectation(expect: &ExpectFailureDoc,
   error_text: &str) -> EndpointResult`: when
   `expect.message.as_ref().is_none_or(|m| m.matches(&Body::Text(error_text
   .to_string())))` → `EndpointResult { endpoint:
   "<failure>".to_string(), outcome: Ok(()), detail: Some(format!(
   "matched expected failure: {error_text}")) }`; else → same endpoint,
   `Err(format!("expected failure mismatch: expected {}, actual
   {error_text}", matcher))` where the matcher renders via its `Display`
   (precedent: reply-body mismatch messages in
   `evaluate_reply_expectation`).
5. Add `pub detail: Option<String>` to `pub struct EndpointResult` (doc
   comment: optional PASS-row detail; the `<failure>` row carries the
   actual rendered error so the typed diagnostic stays visible; all other
   rows `None`). Update EVERY construction site to `detail: None`:
   `evaluate_endpoint`, `evaluate_sequence`,
   `evaluate_reply_expectation`, `settle_failure_result` in `runner.rs`;
   every `EndpointResult {` in `scenario.rs` (grep to enumerate); the
   `ok_row`/`err_row` helpers and any struct literals in
   `runner_tests.rs`, `declared_tests.rs`, `driver_tests.rs`,
   `scenario_tests.rs`, and `junit.rs` (grep
   `EndpointResult {` across `crates/camel-cli/src` and fix all).
6. In `run_phases`, after the inputs loop (all delivered Ok), when
   `doc.expect_failure.is_some()` return immediately, BEFORE settle:
   `TestDocResult { endpoint_results: vec![EndpointResult { endpoint:
   "<failure>".to_string(), outcome: Err("expected the route to fail, but
   delivery succeeded".to_string()), detail: None }], doc_error: None }`.
   (Decided before settling, so no `<settle>` row can appear.)
7. In the driver PASS arm (`test.rs` unit branch), print the detail when
   present, preserving the existing `let _ =` write-discipline:
   `Ok(()) => { passed += 1; match &er.detail { Some(d) => { let _ =
   writeln!(out, "PASS {}#{} — {d}", path.display(), er.endpoint); },
   None => { let _ = writeln!(out, "PASS {}#{}", path.display(),
   er.endpoint); } } }`.
   The scenario PASS arm and junit stay untouched (junit only reads
   `outcome`; `Ok` rows carry no `<failure>` element).
8. In `declared.rs` `declared_labels`, after the sequence push add:
   `if unit.expect_failure.is_some() { labels.push("<failure>".to_string
   ()); }`.
9. Run `cargo fmt -p camel-cli`, the tests below, then
   `cargo clippy -p camel-cli --all-targets -- -D warnings`; fix findings.

**Tests:** (runner-level tests go in `runner_tests.rs`; no doc-parse or
temp-dir helpers exist there yet, so add one local helper: build the YAML
string, `let doc = parse_test_document(&yaml).expect("valid doc");` —
`allow-unwrap` comment per file convention — then
`let (result, _mock) = run_test_doc(&doc, dir).await;` destructuring the
tuple; the fail-bean route is `routes: [{id: r1, from: "direct:start",
steps: [{bean: {name: boom, method: check}}]}]` with `beans: {boom:
{kind: fail, config: {message: boom}}}` — follow the YAML shape of
`examples/yaml-dsl/config/beans-demo*.yaml`; command for the predicate
and runner tests: `cargo test -p camel-cli --lib runner_tests` /
`--lib declared`; expected: compile error before the new symbols exist,
pass after)
- `eligible_route_failure_predicate` (table-driven, sync `#[test]`):
  `ProcessorError` → true; `WithCleanup { primary: Box::new
  (ProcessorError), .. }` → true; `EndpointCreationFailed` → false;
  `WithCleanup { primary: Box::new(ConsumerStopping), .. }` → false;
  `InvalidUri` → false; `ComponentNotFound` → false; `Config` → false;
  `ConfigValidation` → false;
  `ChannelClosed` → false; `RouteError` → true.
- `expect_failure_matching_route_passes` (`#[tokio::test]`): parse doc
  (fail bean message `boom`, `expectFailure: {message: {contains:
  boom}}`) → `run_test_doc(doc, dir)` → `result.doc_error.is_none()`,
  exactly one row labeled `<failure>` with `outcome Ok(())`, `detail`
  Some containing "matched expected failure: Processor error: boom".
- `expect_failure_mismatch_fails`: same route, `expectFailure: {message:
  {equals: other}}` → row `Err`, message contains "expected failure
  mismatch", "equals", and the actual "Processor error: boom";
  `doc_error.is_none()`.
- `expect_failure_route_succeeds_fails`: clean route `direct:start` →
  `mock:out` with `expectFailure: {}` → exactly one row `<failure>`
  `Err` containing "expected the route to fail, but delivery succeeded".
- `expect_failure_ineligible_stays_doc_error`: same fail-bean doc but
  input `to: "direct:missing"` + `expectFailure: {}` →
  `doc_error` Some containing "input to direct:missing failed" (the
  no-consumer `EndpointCreationFailed`), zero rows.
- `expect_failure_stops_at_first_match`: two routes (`direct:a` fails
  `boom` via bean `boomA`; `direct:b` sends to `mock:audit` and then
  fails `other` via bean `boomB` — the mock side effect makes
  non-delivery observable), inputs `[a, b]`, `expectFailure: {message:
  {contains: boom}}` → one `PASS <failure>` row, `doc_error.is_none()`,
  and the returned `MockComponent` reports `received_count("audit") == 0`
  (the second input was never delivered; had it been, the verdict would
  be the `other` mismatch and audit would have counted 1).
- `expect_failure_no_settle_row_on_clean_delivery`: clean `mock:out`
  route + `expectFailure: {}` → exactly one row and its endpoint is
  `<failure>` (never `<settle>`).
- `expect_failure_no_settle_while_claim_held`: delivery returns
  immediately (route `direct:start → to: "seda:slow"`) but a second route
  (`from: "seda:slow"` → a `delay` step of 30s → `to: "mock:out"`;
  verify the declarative delay-step YAML shape against camel-dsl tests)
  holds the in-flight claim well past the 5s settle budget → the run
  still finishes fast with exactly one `<failure>` FAIL row ("expected
  the route to fail, but delivery succeeded") and NO `<settle>` row. If
  a regression settles first, the 5s settle timeout produces a `<settle>`
  row and this test fails — accidental settling is observable.
- `route_failure_without_expect_failure_stays_doc_error`: fail-bean doc
  WITHOUT the key → `doc_error` Some containing "input to direct:start
  failed: Processor error: boom", zero rows (today's behavior, exit-2
  class).
- `declared_labels_includes_failure_row` (in `declared_tests.rs`): parse
  the fail-bean doc with `expectFailure: {}` via `parse_test_document`,
  wrap as `ParsedDocument::Unit(Box::new(doc))`, call `declared_labels`
  → contains exactly one `"<failure>"` entry.

**Acceptance:**
- `cargo test -p camel-cli --lib` exits 0 (document, runner, declared,
  driver, scenario suites all green together).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-cli` exits 0.
- Every `EndpointResult` construction site compiles without needing a
  `Default` impl (grep shows no `..Default::default()` added).

- [x] 1.2

### Task 1.3: Driver end-to-end tests (exit codes, rows, JUnit)

**Files:**
- `crates/camel-cli/src/commands/test/driver_tests.rs` (modified)

**Steps:**
1. Add doc-writer helpers following `write_passing`/`write_failing`:
   `fn write_expect_failure_doc(dir: &Path, name: &str, expect_failure:
   &str, route: FailureRoute)` where `FailureRoute` selects
   `FailBean { message: Option<&str> }` (bean route per the beans-demo
   YAML shape), `Clean` (direct:start → to: "mock:out"), or
   `MissingConsumer { target: &str }` (no route for the target), and
   emits `inputs: [{to: direct:start, body: "x"}]` (or the given target)
   plus the `beans:` block when a bean is used. No `expectReply` in any
   fixture.
2. Add the tests below. Every test uses `#[tokio::test(flavor =
   "multi_thread")]` (file convention), `temp_dir(tag)`, `CleanupPaths`
   where files land under a corpus dir (follow neighboring tests), and
   `run_tests(&[path], &mut out, &mut err)`.
3. Run `cargo fmt -p camel-cli`, the tests, then
   `cargo clippy -p camel-cli --all-targets -- -D warnings`.

**Tests:** (command: `cargo test -p camel-cli --lib driver_tests`;
expected BEFORE Tasks 1.1/1.2 land: every `expect_failure_*` test fails
(the key is an unknown field, so the doc parse-errors at exit 2 instead
of the asserted code/rows); the two `route_failure_without_expect_*`
compatibility tests pass before AND after — they pin today's unchanged
behavior. After both tasks land: all pass)
- `expect_failure_matching_exits_zero`: fail bean message `boom` +
  `expectFailure: {message: {contains: boom}}` → `exit_code == 0`,
  `passed == 1`, `failed == 0`; stdout contains `PASS` line with
  `<failure>` and `Processor error: boom`; summary `1 passed, 0 failed`.
- `expect_failure_equals_full_render_exits_zero`: `expectFailure:
  {message: {equals: "Processor error: boom"}}` → exit 0.
- `expect_failure_regex_exits_zero`: fail bean WITHOUT config message
  (bean `gate`, renders `Processor error: fail bean gate`) +
  `expectFailure: {message: {regex: "fail bean [a-z]+"}}` → exit 0.
- `expect_failure_route_succeeds_exits_one`: Clean route + `expectFailure:
  {}` → exit 1, `failed == 1`; stdout contains `FAIL` and `<failure>` and
  "expected the route to fail"; stdout does NOT contain `<settle>`;
  stderr empty for this doc (no parse/advisory lines beyond the tier
  annotation rules — assert only that no "parse-error" segment appears in
  the summary).
- `expect_failure_mismatch_exits_one`: fail bean `boom` + `expectFailure:
  {message: {equals: other}}` → exit 1; the FAIL line contains "expected
  failure mismatch", "equals", "Processor error: boom".
- `expect_failure_empty_target_exits_two`: input `to: "direct:"` +
  `expectFailure: {}` → exit 2; the stderr document-error line contains
  "failed to create endpoint" (the invalid-URI harness fault surfaced at
  endpoint creation — NOT a bare unknown-field parse error, which any
  build produces); stdout has NO `PASS`/`FAIL` `<failure>` row and the
  summary carries the parse-error segment (doc-error class).
- `expect_failure_missing_consumer_exits_two`: input `to:
  "direct:missing"` (no such route) + `expectFailure: {}` → exit 2; the
  stderr document-error line contains "no consumer registered for
  direct:missing" (the endpoint-creation class — NOT a bare unknown-field
  parse error); no `<failure>` row.
- `expect_failure_multi_input_stops_at_first_match_exits_zero`: route
  `direct:a` fails `boom`, route `direct:b` fails `other`, inputs `[a,
  b]`, matcher contains `boom` → exit 0, one PASS `<failure>` row.
- `expect_failure_conflict_exits_two`: base passing doc + `expectFailure:
  {}` (expects non-empty) → exit 2; stdout contains "parse-error doc";
  stderr contains "mutually exclusive".
- `route_failure_without_expect_failure_exits_two`: fail bean doc
  without the key → exit 2; stderr contains "input to direct:start
  failed: Processor error: boom"; stdout summary contains "parse-error
  doc"; zero passed/failed counts.
- `route_failure_without_expect_failure_junit_error`: the same no-key
  fail-bean doc run through `run_tests_full` with
  `TestRunConfig { files: vec![path.clone()], junit:
  Some(report_path), ..Default::default() }` → the
  report holds the document's suite with `errors="1"` and one `<error>`
  testcase named `<document>` (the delivery failure stays a document
  error without the key).
- `expect_failure_scenario_tier_exits_two`: a document with a
  `scenario:` section plus `expectFailure: {}` → `run_tests` exit 2,
  stderr names the doc (doc-validation class; the scenario parser's
  unknown-field rejection). This test passes BEFORE and AFTER the change
  (the scenario parser already rejects the key today) — it pins that
  behavior.
- `expect_failure_typed_evaluation_diagnostic_visible`: a route with a
  `filter` step whose Simple expression yields a non-boolean —
  `filter: {simple: "${int(header.n) + 1}"}` (`PredicateBlock` carries the
  language key directly and rejects an `expression` field) with input
  `headers: {n: "5"}` so `int(header.n) + 1` evaluates to the number 6
  and the strict-boolean filter fails with the typed evaluation error —
  plus `expectFailure: {message: {regex: "expression failed"}}` → exit
  0; the `PASS <failure>` stdout line contains both `type-mismatch` and
  `filter#0`, per the typed-evaluation canon.
- `expect_failure_junit_report_rows`: fail-bean route (message `boom`) +
  `expectFailure: {message: {equals: other}}` (mismatch) run through
  `run_tests_full(&config, ...)` with `TestRunConfig { files:
  vec![path.clone()], junit: Some(report_path), ..Default::default() }`
  (`run_tests` cannot write reports; `files` must name the doc or the
  config discovers nothing) → report holds
  one testcase named `<failure>` (XML-escaped label) carrying a
  `<failure>` element, `failures="1"`, `errors="0"`; a matching run
  (fail bean + `contains: boom`) → testcase `<failure>` with NO
  `<failure>` element and `failures="0"`.

**Acceptance:**
- `cargo test -p camel-cli --lib driver_tests` exits 0 with all 14 new
  tests.
- `cargo test -p camel-cli --lib` exits 0 (whole lib suite together).
- `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --no-fail-fast` exits 0 (the camel-cli lane row
  from AGENTS.md `## COMPONENT LANES`).
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo fmt --check -p camel-cli` exits 0.

- [x] 1.3

### Task 1.4: Document `expectFailure` in the testing guide

**Files:**
- `docs/src/testing/camel-test.md` (modified)

**Steps:**
1.  Update the `fail`-stub paragraph (the "A `fail` stub surfaces as a
   document error" paragraph in Bean stubs): keep today's default
   behavior for documents without `expectFailure` and add one sentence
   pointing to the new Failure expectation section for documents that
   declare it.
2. Add a new section `## Failure expectation` after `## Reply
   assertions` (before `## Repository stubs`), covering:
   - the key shape: `expectFailure: {}` (any eligible failure) or
     `expectFailure: {message: <matcher>}`; `message` uses the strict
     body-entry grammar (bare string = `equals`; single recognized
     body-matcher key; multi-key/unknown-key/null are document errors);
     `regex` compiles at parse time; `expectFailure` itself must be a
     mapping (null and non-mapping values are document errors).
   - the assertion target: the rendered route-failure error — the text
     the document-error line carries after `input to <to> failed: ` —
     with `equals` matching the FULL render; the two fail-bean renders
     (`Processor error: <message>` and `Processor error: fail bean
     <name>`); recommend `contains`/`regex` for message-only matching.
   - eligibility: the assertion applies to route failures surfaced
     through delivery; harness and authoring faults (invalid target URI,
     no registered `direct:` consumer, producer creation failure,
     unregistered component, configuration error, shutdown signaling)
     stay document errors and exit 2 even under `expectFailure`.
   - interaction rules: mutually exclusive with `expects`, `sequence`,
     and `expectReply` (parse-time document errors naming both keys);
     requires at least one input; `expects: {}` is admitted; `beans`,
     `repositories`, `intercepts`, `env`, `settle` stay declarable.
   - verdict timing: decided at delivery; the first eligible failure
     decides and later inputs are not delivered; settling is skipped, so
     the document never emits a `<settle>` row; a clean delivery fails
     the document before settling.
   - reporting: one `PASS`/`FAIL` row labeled `<failure>`; the PASS line
     carries the matched error text; exit 0 on match, exit 1 on mismatch
     or clean delivery; a `scenario:` document declaring the key is
     rejected as doc-validation (exit 2).
   - one complete YAML example: fail-bean route document with
     `expectFailure: {message: {contains: "boom"}}`.
3. Update the exit-codes paragraph in `## CI output and filters`: the
   verdict-failure list gains the failure expectation (a mismatch OR a
   clean delivery under `expectFailure` exits 1; a match exits 0); the
   document-validation list gains ineligible delivery failures under
   `expectFailure` (keep the precedence sentence unchanged). In the same
   section's `--junit` paragraph, add `<failure>` to the testcase-label
   enumeration "(endpoint name, `reply[i] <to>` reply label, `<settle>`,
   `<failure>`)" and scope the `<error>` sentence's "input delivery
   failure" the way the spec does: ineligible delivery failures stay
   `<error>` whether or not the document declares `expectFailure`; only
   an eligible route failure under `expectFailure` becomes an assertion
   row instead.
4. Reconcile the two other delivery-error sentences in the guide: in
   `## Reply assertions`, scope "A delivery error is a document error" to
   documents without `expectFailure` (a document cannot declare both
   keys, so the sentence just gains "for documents without
   `expectFailure`"); in `## Bean stubs`, keep the fail-stub paragraph's
   default-behavior claim and add the pointer (step 2).
5. Keep every other section byte-identical. Match the existing prose
   style: short declarative sentences, no future tense, tables where the
   document already uses them.
6. Run `mdbook test` from `docs/` (the doc-guide-test gate runs because
   docs changed).

**Tests:**
- `mdbook test` (from `docs/`): exits 0.
- Manual prose check: the new section names every parse-time rejection
  message exactly as implemented in Task 1.1 (grep the six messages
  against `document.rs`).

**Acceptance:**
- `mdbook test` exits 0.
- `docs/src/testing/camel-test.md` mentions `expectFailure` in the Bean
  stubs section, carries the new section, and the exit-codes paragraph
  includes the carve-out (grep-verified).
- No other section modified (git diff shows only the described hunks).

- [x] 1.4
