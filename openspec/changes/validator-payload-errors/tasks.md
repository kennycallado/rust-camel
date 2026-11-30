# Tasks: validator-payload-errors

## camel-component-validator

### Task 1.1: JSON payload and schema-rejection failures become ValidationError

**Files:**
- `crates/components/camel-validator/src/compiled.rs` (modified)

**Steps:**
1. In the `#[cfg(test)] mod tests` block of `compiled.rs`, add
   `json_schema_rejection_is_a_validation_error`: write a temp `.json` schema
   `{"type":"object","properties":{"x":{"type":"integer"}}}`, compile it with
   `compile_temp_schema`, validate `Body::Text("{\"x\":\"s\"}")`, and assert
   `matches!(err, CamelError::ValidationError(_))` plus the message contains
   `is not of type "integer" at /x`.
2. Run that test BEFORE changing production code:
   `cargo test -p camel-component-validator --lib json_schema_rejection_is_a_validation_error`.
   Expected: FAIL because the current variant is `ProcessorError`. Record the
   failure text in the task result (this is the reproduction).
3. Add `body_that_is_not_json_is_a_validation_error`: same schema, validate
   `Body::Text("{oops")`, assert `CamelError::ValidationError` and the message
   contains `body is not valid JSON`.
4. Add `non_object_payload_against_object_schema_is_a_validation_error`: schema
   `{"type":"object"}`, validate `Body::Text("[1,2]")`, assert
   `CamelError::ValidationError` and the message contains `is not of type
   "object"`.
5. Change the three `CamelError::ProcessorError` sites in `validate_json` to
   `CamelError::ValidationError`: the `Body::Text` parse arm, the `Body::Bytes`
   parse arm, and the non-empty `violation_messages` arm. Keep the message
   strings byte-identical.
6. Update `validation_failure_message_byte_identical` (around line 905) so the
   expected prefix is `Validation failed: ` instead of `Processor error: `;
   keep the `JSON Schema validation failed:\n"s" is not of type "integer" at
   /x` suffix byte-identical.

**Tests:** (executable spec — name, arrange, act, assert, command, expected)
- `json_schema_rejection_is_a_validation_error`: schema requiring integer `/x`
  exists → validate `{"x":"s"}` → `matches!(err, CamelError::ValidationError(_))`
  and message contains `is not of type "integer" at /x` → `cargo test -p
  camel-component-validator --lib json_schema_rejection_is_a_validation_error`
  → FAILS before step 5, PASSES after.
- `body_that_is_not_json_is_a_validation_error`: JSON schema exists → validate
  `{oops` → `CamelError::ValidationError` and message contains `body is not
  valid JSON` → same command with the test name → PASSES after step 5.
- `non_object_payload_against_object_schema_is_a_validation_error`: object
  schema exists → validate `[1,2]` → `CamelError::ValidationError` and message
  contains `is not of type "object"` → same command → PASSES after step 5.
- `validation_failure_message_byte_identical`: existing test updated → expects
  `Validation failed: JSON Schema validation failed:\n"s" is not of type
  "integer" at /x` → same command → PASSES after step 6.

**Acceptance:**
- The reproduction failure is recorded in the task result.
- `cargo test -p camel-component-validator --lib` exits 0.
- Existing valid-JSON tests stay green (the spec "valid JSON body passes
  unchanged" scenario).
- No message string other than the `Display` prefix changed in the assertions.

- [x] 1.1

### Task 1.2: YAML payload and schema-rejection failures become ValidationError

**Files:**
- `crates/components/camel-validator/src/compiled.rs` (modified)

**Steps:**
1. Add `yaml_schema_rejection_is_a_validation_error`: write a temp `.yaml`
   schema `type: object\nproperties:\n  x:\n    type: integer\n`, compile it
   with `compile_temp_schema`, validate `Body::Text("x: s")`, assert
   `CamelError::ValidationError` and the message contains `is not of type
   "integer" at /x`.
2. Add `body_that_is_not_yaml_is_a_validation_error`: same schema, validate
   `Body::Text("x: [unclosed")`, assert `CamelError::ValidationError` and the
   message contains `body is not valid YAML`.
3. Change the three `CamelError::ProcessorError` sites in `validate_yaml` to
   `CamelError::ValidationError`: the YAML parse arm, the YAML-to-JSON
   conversion arm, and the non-empty `violation_messages` arm. Keep the message
   strings byte-identical.
4. Do NOT change the `_ =>` unsupported-body-variant arm in either
   `validate_json` or `validate_yaml`; it stays `ProcessorError` per the
   blessed boundary.

**Tests:**
- `yaml_schema_rejection_is_a_validation_error`: YAML schema requiring integer
  `/x` exists → validate `x: s` → `CamelError::ValidationError` and message
  contains `is not of type "integer" at /x` → `cargo test -p
  camel-component-validator --lib yaml_schema_rejection_is_a_validation_error`
  → PASSES after step 3.
- `body_that_is_not_yaml_is_a_validation_error`: YAML schema exists → validate
  `x: [unclosed` → `CamelError::ValidationError` and message contains `body is
  not valid YAML` → same command with the test name → PASSES after step 3.
- Existing YAML tests (`yaml_format_email_rejected_by_default` and siblings)
  stay green.

**Acceptance:**
- `cargo test -p camel-component-validator --lib` exits 0.
- The unsupported-variant arms are untouched (`git diff` shows no change on
  those lines).

- [x] 1.2

### Task 1.3: Pin the internal-fault and unsupported-variant sides of the boundary

**Files:**
- `crates/components/camel-validator/src/compiled.rs` (modified)

**Steps:**
1. Add a `validate_err: Option<ValidatorError>` field to the test-only
   `MockBridge` in the `compiled.rs` test module; return it from the
   `XsdBridge::validate` implementation when present. Update every existing
   `MockBridge` literal in the module to add `validate_err: None`.
2. Add `internal_schema_fault_stays_a_processor_error`: write a temp `.xsd`
   file containing exactly `<xs:schema/>` (the existing fixture at
   `compiled.rs:731-733`); build a `ValidatorConfig` from the URI; compile with
   a `MockBridge` whose `validate_err` is
   `Some(ValidatorError::transport_with_source("bridge down",
   std::io::Error::other("socket closed")))`; validate `Body::Xml`; assert
   `matches!(err, CamelError::ProcessorError(_))`.
3. Add `unsupported_body_variant_stays_a_processor_error`: compile a JSON
   schema and call `compiled.validate(&Body::Empty)`; compile a YAML schema and
   call `compiled.validate(&Body::Bytes(bytes::Bytes::from_static(b"x: 1")))`
   if `bytes` is already available in the module, otherwise use
   `Body::Json(serde_json::json!({}))`; assert both return
   `CamelError::ProcessorError` and the JSON message names the accepted
   variants while the YAML message names `Body::Text`.

**Tests:**
- `internal_schema_fault_stays_a_processor_error`: XSD validator with a
  bridge whose `validate` returns `ValidatorError::Transport` → validate
  `Body::Xml("<order/>")` → `CamelError::ProcessorError` → `cargo test -p
  camel-component-validator --lib internal_schema_fault_stays_a_processor_error`
  → PASSES.
- `unsupported_body_variant_stays_a_processor_error`: JSON validator →
  `validate(&Body::Empty)` → `CamelError::ProcessorError` and message names
  the accepted variants; YAML validator → `validate(&Body::Json(
  serde_json::json!({})))` → `CamelError::ProcessorError` and message names
  `Body::Text` → same command with the test name → PASSES.
- `endpoint_creation_fails_for_missing_schema` (existing, component.rs) stays
  green and covers the route-build scenario.

**Acceptance:**
- `cargo test -p camel-component-validator --lib` exits 0.
- `cargo test -p camel-component-validator endpoint_creation_fails_for_missing_schema`
  exits 0.
- `git diff` shows no production-code change in this task (tests and the mock
  only).

- [x] 1.3

### Task 1.4: Prove the 400/500 statuses through the real HTTP consumer

**Files:**
- `crates/components/camel-validator/Cargo.toml` (modified)
- `crates/components/camel-validator/tests/http_status.rs` (new)

**Steps:**
1. Add `camel-component-http = { workspace = true }` to
   `[dev-dependencies]` in the crate manifest (test-only, workspace crate).
2. In `tests/http_status.rs`, write a harness that:
   - binds `tokio::net::TcpListener::bind("127.0.0.1:0")`, reads the port, and
     stages it with
     `camel_component_http::ServerRegistry::global().stage_listener(listener).await.expect("stage validator test listener")`;
   - writes one temp `.json` schema
     `{"type":"object","properties":{"x":{"type":"integer"}}}`;
   - builds a YAML route set with two routes, both with
     `- stream_cache: true` before the validator:
     `from: http://127.0.0.1:<port>/validate` → `to: validator:<schema>`, and
     `from: http://127.0.0.1:<port>/oversized` →
     `to: validator:<schema>?maxPayloadBytes=16`;
   - creates a `CamelContext`, registers `ValidatorComponent::new()` and
     `HttpComponent::new()`, adds the parsed route definitions, and starts it.
3. Write a raw HTTP/1.1 client helper: `TcpStream::connect` under a 5 s
   `tokio::time::timeout`, write a request that includes
   `Content-Type: application/json`, `Content-Length: <body.len()>`, and
   `Connection: close`, read to EOF under a 10 s timeout, and parse the status
   line and body.
4. Add `validation_error_from_the_validator_answers_400`: POST
   `{"x":"s"}` to `/validate`; assert status 400; parse the body with
   `serde_json::from_slice::<serde_json::Value>`; assert
   `v["error"] == "validation_error"` and `v["message"].as_str()` contains
   `is not of type "integer" at /x`.
5. Add `processor_error_from_the_validator_answers_500`: POST
   `{"x":1,"pad":"0123456789"}` (26 bytes) to `/oversized`; assert status 500.
   Then POST the same 26-byte body to `/validate` and assert status 200, so the
   only difference between the two responses is `maxPayloadBytes=16`.
6. Stop the context at the end of each test.

**Tests:**
- `validation_error_from_the_validator_answers_400`: live HTTP consumer +
  validator route → POST schema-rejected JSON → status 400, parsed body
  `error == "validation_error"`, message contains `is not of type "integer" at
  /x` → `cargo test -p camel-component-validator --test http_status
  validation_error_from_the_validator_answers_400` → PASSES.
- `processor_error_from_the_validator_answers_500`: live HTTP consumer +
  validator route with `maxPayloadBytes=16` → POST oversized body → status 500;
  the same body on the unlimited route → status 200 → same command with the
  test name → PASSES.

**Acceptance:**
- `cargo test -p camel-component-validator --test http_status` exits 0.
- `cargo xtask lint-no-raw-http-test-server`, `cargo xtask lint-unbounded-wait`,
  `cargo xtask lint-publish-cycles`, and `cargo xtask lint-component-deps` exit
  0 (no response literal, every socket wait bounded, the new workspace dev-dep
  is acyclic, no `camel_core::` reference in production source).
- No `tokio::time::sleep` without an `// allow-test-sleep:` marker.

- [x] 1.4
