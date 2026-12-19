# Design: camel-test-unit-body-json

## Audit (bd rc-90k8i / camel-112)

### Unit-tier delivery path (camel-cli)

1. **Parse**: `crates/camel-cli/src/commands/test/document.rs`
   - `document.rs:273-279` — `TestInput.body: Option<InputBody>` (serde custom
     deserializer `deserialize_option_input_body`, `document.rs:382`).
   - `document.rs:284-291` — `enum InputBody { Text(String), Json(serde_json::Value) }`;
     doc comment: "YAML object or array body, carried as JSON".
   - `document.rs:316-325` — `input_body_from_value`: `String → Text`,
     `Object | Array → Json`, null/bool/number scalar → rejected with the
     `unsupported body scalar: ` sentinel (exit 2).
   - Parse-level proof that map/array bodies are accepted: `document_tests/parsing.rs:506-516`.
2. **Deliver**: `crates/camel-cli/src/commands/test/runner.rs`
   - `runner.rs:251-258` — `deliver_input` maps the body:
     ```rust
     let body = match &input.body {
         Some(InputBody::Text(s)) => Body::Text(s.clone()),
         Some(InputBody::Json(v)) => Body::Json(v.clone()),
         None => Body::Empty,
     };
     ```
     `git log -L` shows the `Json` arm unchanged since the tier's inception
     (`e73cd13d7`, 2026-08-21 — pre-dating the 2026-10-08 filing).
   - `runner.rs:787-901` — inputs deliver sequentially through
     `DirectProducer::oneshot`; `runner.rs:626-645` evaluates `expectReply`
     against the reply message (the final input message on a pass-through route)
     and renders `verdict_note` — the same note chain as the mock path.
3. **Transport**: `crates/components/camel-direct/src/lib.rs` — `DirectProducer`
   passes the exchange to the consumer pipeline verbatim (no body rewriting).
4. **Observe**: `crates/components/camel-mock/src/inner.rs:565-576` `clone_body`
   preserves `Body::Json` on capture; matchers live in the shared algebra host
   (`camel-matchers` consumption per ADR-0072 §3, canon requirement "shared
   matcher algebra consumption"); variant-tagged equality `body_eq`
   (`assert.rs:713-721`); `json_value` (`matcher.rs:284-290`) accepts JSON or
   parseable text for `jsonSubset`/`jsonSchema`; the `log:` component renders
   `Body::Json` compact (`camel-component-log` lib.rs:340, since `26c2daa93`).

**Live repro (v0.74.0, worktree at 5cff4172c, built binary, scratch documents):**
all four control documents PASS —
- map body `{a: 1}` + `bodies: [{equals: {a: 1}}]` → PASS (variant-tagged
  `body_eq`: the mock provably observed `Body::Json`, not text, not empty),
- same map + `jsonSubset: {a: 1}` → PASS,
- array body `[1, 2]` + `equals: [1, 2]` → PASS,
- scalar `body: "x"` + `equals: "x"` → PASS (control).

**The filed symptom does not reproduce at HEAD.** Delivery is variant-faithful
and every observation seam handles `Body::Json`.

**Actual defect found by the audit (the report's likely origin).** Expectation
payloads map string → `Body::Text` and map/array → `Body::Json`
(`document.rs:447-452 body_from_json`), and equality is variant-tagged
(`assert.rs:715-719`): `equals: '{"a":1}'` (a string payload) NEVER matches a
delivered `Body::Json`. `mismatch_note` returns `None` for `Equals`
(`matcher.rs:176`), so the FAIL renders
`expected equals {"a":1}, got {"a":1}` — both sides visually identical, no
variant named (verified live). A user asserting a map body as a string sees an
apparently contradictory failure and can misdiagnose it as "the body did not
arrive as I sent it".

### Scenario-tier convention (reference)

- `crates/camel-integration-test/src/adapters/http.rs:1102-1108` —
  `value_to_wire`: `Null → empty bytes`, `String → exact bytes`, other → compact
  JSON bytes. No content-type header is synthesized on sends; received bodies
  are interpreted as JSON only when the wire carries `application/json`
  (`http.rs:1151-1152 wire_body_to_value`).
- `camel-api` conversions serialize Json compact
  (`body_converter.rs:71-72`, `body.rs into_bytes`).

### Canon spec (openspec/specs/mock-testkit/spec.md)

- Parse-level body coverage only: "unsupported body scalar rejected"
  (spec.md:148-152). Nothing states unit-tier delivery semantics of map/array
  bodies → delivery scenarios are ADD-only.
- The canon "shared matcher algebra consumption" requirement (spec.md:1468-1480)
  mandates byte-identical mock diagnostics. The new `Equals` shape note is an
  explicit, scoped exception carved out by its own ADDED requirement — it does
  not modify that requirement or any existing scenario header.

## Approach

**Delivery stays typed and unchanged.** The mission's candidate fixes (serialize
structured bodies to JSON text / reject map-array bodies at parse) address a
defect the audit disproves. Text serialization would additionally desynchronize
delivery from the expectation side, which already constructs `Body::Json` for
map/array payloads (`body_from_json`) — though `jsonSubset`/`jsonSchema` would
still accept parseable text (`json_value`), typed delivery is the live-proven,
symmetric behaviour. Rejecting would delete a parsed, tested document
capability. The smallest sound change:

1. **Regression tests** (executable) pinning delivered form + the new
   diagnostic. Full test spec below.
2. **Diagnostic fix** (owner: `camel-component-mock`, the shared algebra host —
   ADR-0072 §3): `BodyMatcher::mismatch_note` gains an `Equals` arm —
   - expected `Body::Text`, received `Body::Json` → `body is JSON, expected text`
   - expected `Body::Json`, received `Body::Text` → `body is text, expected JSON`
   - every other cross-variant pair — including `Body::Bytes`, `Body::Xml`,
     `Body::Empty`, and `Body::Stream` on either side (mock capture preserves
     Stream, `inner.rs:565-575`) — carries the single static fallback note
     `body variant differs from expected`
   - equal variants → `None` (unchanged `Display` rendering)
   The `mismatch_note(&self, actual: &Body) -> Option<&'static str>` signature
   is preserved. Rendering: the ordered endpoint-assertion path and the
   `expectReply` path are the only rendering paths that change — both render
   the note through the existing `verdict_note` chain — and the public note
   helpers (`mismatch_note`/`verdict_note`) expose the new note to programmatic
   `camel-test` kit consumers as well. Both call sites evaluate `matches()`
   before rendering the note (`assert.rs:523-534` ordered bodies;
   `runner.rs:626-645` replies), so verdicts and exit codes are unchanged.
   `anyOrder` rendering is untouched (its only extra detail remains
   `jsonSchema`, `assert.rs:488-505,679-685`). Matcher semantics unchanged:
   variant mismatch stays a non-match.
3. **Spec**: ADD-only delta — "Unit-tier input body delivery" (delivery
   semantics) and "Body matcher shape mismatch diagnostics" (the scoped
   exception to byte-identical diagnostics). No existing scenario header changes.
4. **Docs**: one accurate statement in `docs/src/testing/camel-test.md` — map/
   array input bodies deliver as JSON and `equals` is variant-tagged (assert a
   map payload to match a map body; a string payload matches text; a shape
   mismatch now names itself in the failure).

## Executable test spec (Task 1)

CLI driver tests (`crates/camel-cli/src/commands/test/driver_tests.rs`, existing
harness style: temp dir + document files + `run_tests(&[path], &mut out, &mut err)`
+ summary/stdout assertions; pass-through route `direct:in → mock:out` in every
document):

- `map_body_delivers_as_json` — input `body: {a: 1}`;
  `expects: {mock:out: {count: 1, bodies: [{equals: {a: 1}}]}}`;
  assert exit 0, `1 passed, 0 failed`, out contains `PASS`. (Variant-tagged
  proof the mock observed `Body::Json`.)
- `array_body_delivers_as_json` — input `body: [1, 2]`; `equals: [1, 2]`;
  assert exit 0, PASS row.
- `string_body_delivers_unchanged` — input `body: "x"`; `equals: "x"`;
  assert exit 0, PASS row (text body, no serialization added).
- `absent_body_delivers_empty` — input declares no `body`;
  `bodies: [{exists: null}]`; assert exit 1, FAIL row, out contains `Empty`
  (`exists` fails only on `Body::Empty`; `compact_body(Empty)` renders `Empty`;
  `equals: null` would test JSON null, not absence — null input bodies are
  rejected at parse, `document.rs:316-325`).
- `text_equals_against_json_body_names_shape` — input `body: {a: 1}`;
  `equals: '{"a":1}'`; assert exit 1 and out contains `body is JSON, expected
  text`.
- `json_equals_against_text_body_names_shape` — input `body: "x"`;
  `equals: {other: 1}` (map payload → `Body::Json` expected); assert exit 1 and
  out contains `body is text, expected JSON`.
- `equal_variant_value_mismatch_has_no_shape_note` — input `body: {a: 1}`;
  `equals: {a: 2}`; assert exit 1, FAIL names the `equals` matcher and the
  received body, and out contains neither note string.
- `reply_text_equals_against_json_reply_names_shape` — input `body: {a: 1}` +
  `expectReply: {body: '{"a":1}'}` on the pass-through route (reply = final
  input message = `Body::Json`); assert exit 1, reply-row FAIL contains
  `body is JSON, expected text`.

Mock unit tests (`crates/components/camel-mock/src/matcher.rs` `#[cfg(test)]`,
existing style): `Equals(Text).verdict_note(&Json)` → `Some("body is JSON,
expected text")`; `Equals(Json).verdict_note(&Text)` → `Some("body is text,
expected JSON")`; `Equals(Json).verdict_note(&Json)` → `None` (value mismatch);
`Equals(Text).matches(&Json)` stays `false` (semantics pin);
`equals_cross_variant_fallback_note` — `Equals(Bytes).verdict_note(&Stream)`
and `Equals(Xml).verdict_note(&Bytes)` → `Some("body variant differs from
expected")` (Stream constructed as in `camel-component-log` lib.rs:932;
fallback covers Bytes/Xml/Empty/Stream pairs).

## Affected crates

- `camel-component-mock`: `mismatch_note` Equals arm + unit tests.
- `camel-cli`: driver tests only.
- docs (`docs/src/testing/camel-test.md`), openspec delta.

## Verification lanes (AGENTS.md ## COMPONENT LANES, both required)

- `cargo test -p camel-component-mock` (registered mock lane).
- `cargo test -p camel-cli --no-default-features --features flavor-regular,exec
  --no-fail-fast` (registered CLI lane).
- Supplemental: `cargo test -p camel-cli --lib` (mission gate; `commands::test`
  suites must pass, pre-existing `commands::job` environmental failures
  recorded if they manifest).

## Architecture boundaries

Testkit-only. No `camel-api::Body` semantic change, no component pipeline
change, no DSL change, no data-plane (`camel-core`) change. The diagnostic lives
in the shared matcher algebra's host (`camel-component-mock`) so both the unit
tier's grammar and any future consumer inherit it (ADR-0072 §3, ADR-0064
two-tier contract); the regression tests exercise the CLI driver end-to-end.

## Alternatives considered

- **Serialize structured bodies to JSON text** (mission's preferred fix):
  rejected — the defect it targets does not exist (typed delivery is
  live-proven and symmetric with the expectation side's `Body::Json`
  construction); it would desynchronize that symmetry.
- **Reject map/array bodies at parse** (named error, exit 2): destroys a
  documented, parsed, tested document capability (`parsing.rs:506-516`) and
  diverges from the scenario tier, which delivers structured values as JSON
  (`value_to_wire`). Rejected.
- **Untag equality** (compare rendered text across variants so
  `equals: '{"a":1}'` matches a delivered `Body::Json`): rejected — silently
  changes matcher semantics and existing test outcomes (canon renders this
  exact shape through the migration note); the shape note makes the mismatch
  explicit instead, keeping semantics frozen.
- **Content-type synthesis** on `direct:` inputs: no wire hop exists in-process;
  the scenario tier synthesizes none. Rejected.
