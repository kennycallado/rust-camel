# Tasks: camel-test-unit-body-json

Single-phase change (design.md has no `## Phases` section). Task order follows
the dependency: the mock diagnostic (1.1) lands before the CLI failure-text
tests (2.1) that pin its rendering.

## camel-component-mock

### Task 1.1: `Equals` shape-mismatch notes in `BodyMatcher::mismatch_note`

**Files:**
- `crates/components/camel-mock/src/matcher.rs` (modified)

**Steps:**
1. In `impl BodyMatcher`, replace the `mismatch_note` arm
   `BodyMatcher::Equals(_) | BodyMatcher::Exists => None` (matcher.rs:172) with
   an `Equals` arm matching the (expected, actual) variant pair — exactly the
   blessed three-note contract:
   - expected `Body::Text`, received `Body::Json` → `"body is JSON, expected text"`
   - expected `Body::Json`, received `Body::Text` → `"body is text, expected JSON"`
   - every other differing pair (`Body::Bytes`/`Body::Xml`/`Body::Empty`/`Body::Stream`
     on either side, and Text/Json expected against Bytes/Xml/Empty/Stream
     received) → `"body variant differs from expected"`
   - equal variants → `None`
   Keep `BodyMatcher::Exists => None` unchanged and keep the signature
   `fn mismatch_note(&self, actual: &Body) -> Option<&'static str>`. Do not
   touch `matches()` — a variant mismatch stays a non-match.
2. In the file's existing `#[cfg(test)]` module (matcher.rs:293-532, which
   constructs `Body`/`BodyMatcher` values and calls `mismatch_note`/
   `violation_note` — these are the first tests to call `verdict_note`),
   add the four tests specified below.
3. Run `cargo fmt` on the crate and `cargo clippy -p camel-component-mock
   --all-targets -- -D warnings`; fix any output until both are clean.

**Tests:** (unit, in `matcher.rs` `#[cfg(test)]`; sync `#[test]` fns, existing style;
`verdict_note` returns `Option<String>`, so every assertion compares
`.as_deref()` against the expected `Some("…")`/`None`)
- `equals_text_expected_json_received_note`: arrange
  `BodyMatcher::Equals(Body::Text("{\"a\":1}".into()))` → act
  `.verdict_note(&Body::Json(serde_json::json!({"a": 1})))` → assert
  `.as_deref() == Some("body is JSON, expected text")` and
  `.matches(&Body::Json(serde_json::json!({"a": 1})))` is `false`.
- `equals_json_expected_text_received_note`: arrange
  `BodyMatcher::Equals(Body::Json(serde_json::json!({"a": 1})))` → act
  `.verdict_note(&Body::Text("{\"a\":1}".into()))` → assert
  `.as_deref() == Some("body is text, expected JSON")` and
  `.matches(&Body::Text("{\"a\":1}".into()))` is `false`.
- `equals_equal_variant_no_note`: arrange
  `BodyMatcher::Equals(Body::Json(serde_json::json!({"a": 1})))` → act
  `.verdict_note(&Body::Json(serde_json::json!({"a": 2})))` → assert
  `.as_deref() == None`.
- `equals_cross_variant_fallback_note`: arrange
  `BodyMatcher::Equals(Body::Bytes(b"x".to_vec().into()))` → act
  `.verdict_note(&Body::Stream(camel_component_api::StreamBody { stream:
  std::sync::Arc::new(tokio::sync::Mutex::new(None)), metadata:
  Default::default() }))` → assert `.as_deref() == Some("body variant differs
  from expected")`; additionally
  `BodyMatcher::Equals(Body::Xml("<a/>".into())).verdict_note(&Body::Bytes(b"y".to_vec().into())).as_deref()`
  → `Some("body variant differs from expected")`.

**Acceptance:**
- `cargo test -p camel-component-mock` exits 0 (all existing tests + the 4 new).
- `cargo clippy -p camel-component-mock --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- No new `unwrap()` outside tests (`cargo xtask lint-unwrap` stays green).

- [x] 1.1

## camel-cli

### Task 2.1: Delivery regression + diagnostic driver tests

**Files:**
- `crates/camel-cli/src/commands/test/driver_tests.rs` (modified)

**Steps:**
1. Add a fixture writer `write_body_doc(dir: &Path, name: &str, body_line: &str,
   expect_reply: &str, expects: &str) -> PathBuf` following the existing
   per-fixture writer style (`write_passing`, `write_absence_doc`): writes a
   document with the pass-through route `routes: [{id: r1, from:
   "direct:start", steps: [{to: "mock:out"}]}]`, an `inputs:` list with one
   input `- to: "direct:start"` plus the given `body_line` (empty string = no
   `body` key) and the given `expect_reply` block inserted under the input
   (empty string = no `expectReply` key), and an `expects:` top-level key whose
   value wraps the given `expects` fragment under the endpoint key — the full
   block is `expects:\n  mock:out:\n    <expects fragment>` (an empty
   `expects` string omits the whole `expects:` key, valid only with
   `expectReply` present). Returns the path.
2. Add the eight `#[tokio::test(flavor = "multi_thread")]` tests below, each
   using `temp_dir` + `CleanupPaths` (existing helpers), calling
   `run_tests(&[path], &mut out, &mut err).await`, and asserting exactly:
   - `map_body_delivers_as_json`: body_line `body:\n      a: 1`, expects
     fragment `count: 1\n    bodies:\n      - equals: {a: 1}` (wrapped under
     `mock:out:` by the writer) → assert
     `summary.exit_code == 0`, `summary.passed == 1`, out contains `PASS`.
     (Variant-tagged `body_eq` proof the mock observed `Body::Json`.)
   - `array_body_delivers_as_json`: body_line `body: [1, 2]`, expects fragment
     `count: 1\n    bodies:\n      - equals: [1, 2]` → exit 0, `passed == 1`,
     out contains `PASS`.
   - `string_body_delivers_unchanged`: body_line `body: "x"`, expects fragment
     `count: 1\n    bodies:\n      - equals: "x"` → exit 0, `passed == 1`, out
     contains `PASS`.
   - `absent_body_delivers_empty`: body_line empty, expects fragment
     `count: 1\n    bodies:\n      - exists: null` → assert
     `summary.exit_code == 1`, `summary.failed == 1`, out contains `FAIL`,
     out contains `exists`, out contains `Empty` (`exists` fails only on
     `Body::Empty`; `compact_body(Empty)` renders `Empty`).
   - `text_equals_against_json_body_names_shape`: body_line
     `body:\n      a: 1`, expects fragment
     `count: 1\n    bodies:\n      - equals: '{"a":1}'` → exit 1, the FAIL row
     contains `body is JSON, expected text`.
   - `json_equals_against_text_body_names_shape`: body_line `body: "x"`,
     expects fragment `count: 1\n    bodies:\n      - equals: {other: 1}` →
     exit 1, the FAIL row contains `body is text, expected JSON`.
   - `equal_variant_value_mismatch_has_no_shape_note`: body_line
     `body:\n      a: 1`, expects fragment
     `count: 1\n    bodies:\n      - equals: {a: 2}` → exit 1, the FAIL row
     contains `expected equals {"a":2}, got {"a":1}`, and the FAIL row contains
     none of the three note strings (`body is JSON, expected text`,
     `body is text, expected JSON`, `body variant differs from expected`).
   - `reply_text_equals_against_json_reply_names_shape`: body_line
     `body:\n      a: 1`, expect_reply
     `expectReply:\n      body: '{"a":1}'`, expects fragment empty (document
     omits `expects`, valid when an input declares `expectReply`) → exit 1, the
     reply FAIL row labelled `reply[0] direct:start` contains
     `body is JSON, expected text`.
3. Run `cargo fmt` and `cargo clippy -p camel-cli --all-targets -- -D warnings`;
   fix until clean.
4. Run `cargo test -p camel-cli --lib commands::test` and confirm all eight new
   tests pass alongside the existing suites.

**Tests:** (the eight driver tests above ARE the executable test spec; command below)

**Acceptance:**
- `cargo test -p camel-cli --lib commands::test` exits 0 with the eight new
  tests present and passing (fast filtered check).
- `cargo test -p camel-cli --lib` (unfiltered mission gate) exits 0, or any
  `commands::job` environmental failures are recorded separately in the task
  report (known pre-existing class; `commands::test` suites must pass).
- `cargo test -p camel-cli --no-default-features --features
  flavor-regular,exec --no-fail-fast` (the registered CLI lane) exits 0.
- `cargo clippy -p camel-cli --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- No new `unwrap()` outside tests (`// allow-unwrap` markers only where the
  existing file already uses them).

- [x] 2.1

## docs

### Task 3.1: Document input-body delivery and variant-tagged equals

**Files:**
- `docs/src/testing/camel-test.md` (modified)

**Steps:**
1. In the section describing the unit-tier `inputs` block (the file currently
   documents the matcher grammar and `expectReply` but not input-body
   delivery), add one paragraph, English, matching the implemented behaviour
   exactly: a string `inputs[].body` delivers to the route as text; a map or
   array delivers as JSON (`Body::Json`); an absent `body` delivers empty.
   `equals` is variant-tagged: a string payload matches a text body and a
   map/array payload matches a JSON body — assert `equals: {a: 1}` to match the
   delivered `{a: 1}`, not `equals: '{"a":1}'`. When the expected and received
   variants differ, the FAIL message names the mismatch on ordered mock
   assertions and `expectReply` rows (not on the `anyOrder` diagnostic path);
   `body is JSON, expected text` and `body is text, expected JSON` are the
   text/JSON examples, other cross-variant pairs render the static fallback
   note; equal-variant value mismatches render without a note.
2. Run `cargo xtask lint-doc-links` and fix any reported link issue.

**Tests:**
- Documentation-only change; no new test. Verification is the gate below.

**Acceptance:**
- The paragraph states the three delivery forms and the two note strings
  verbatim as implemented.
- `cargo xtask lint-doc-links` exits 0.

- [x] 3.1
