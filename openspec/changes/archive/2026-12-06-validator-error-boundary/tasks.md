# Tasks: validator-error-boundary

Single-phase change (design.md has no `## Phases` section). All work in
`camel-component-validator`. Blessed spec:
`openspec/changes/validator-error-boundary/specs/validator-component/spec.md`
(MODIFIED "Validator failure boundary and transport status"). Code base for
line numbers: `daa76ad64`.

## camel-component-validator

### Task 1.1: Protobuf unsupported-variant arm becomes ProcessorError (rc-qw2wf fix)

**Files:**
- `crates/components/camel-validator/src/compiled.rs` (modified)
- `crates/components/camel-validator/src/component_protobuf_tests.rs` (modified)

**Steps:**
1. In `validate_protobuf` (compiled.rs, catch-all `_` arm inside the
   `let json: Cow<'_, str> = match body { ... }` at ~line 676), replace
   `return Err(CamelError::ValidationError(
   "protobuf validator requires Body::Json, Body::Text, or Body::Bytes"
   .to_string()));` with
   `return Err(CamelError::ProcessorError(
   "protobuf validator requires Body::Json, Body::Text, or Body::Bytes; a stream body must be converted first (stream_cache)".to_string()));`
   — exactly this one-line message, same string-literal style as the JSON
   arm two functions above. Do NOT touch any other arm in the function:
   every `CamelError::ValidationError(... "protobuf validation failed: ...")`
   mapping stays.
2. In `component_protobuf_tests.rs`, delete the test
   `protobuf_unsupported_body_variant_rejected` (~line 311, it pins the buggy
   `ValidationError` mapping) and add in its place:

   ```rust
   #[tokio::test]
   async fn protobuf_unsupported_body_variant_is_processor_error() {
       let f = proto_file();
       let ep = protobuf_endpoint(f.path(), "");
       let producer = ep.create_producer(rt(), &ProducerContext::new()).unwrap();
       let stream = tokio_stream::iter(vec![
           Ok::<_, camel_component_api::CamelError>("<a/>".into()),
       ]);
       let body = camel_component_api::Body::Stream(camel_api::StreamBody {
           stream: std::sync::Arc::new(tokio::sync::Mutex::new(Some(Box::pin(stream)))),
           metadata: Default::default(),
       });
       let err = producer
           .oneshot(Exchange::new(Message::new(body)))
           .await
           .expect_err("an unconverted stream body must fail validation");
       assert!(
           matches!(&err, CamelError::ProcessorError(_)),
           "expected CamelError::ProcessorError, got: {err}"
       );
       assert!(
           err.to_string().contains("stream_cache"),
           "the message must name the conversion mechanism: {err}"
       );
       assert!(
           err.to_string()
               .contains("requires Body::Json, Body::Text, or Body::Bytes"),
           "the message must name the accepted variants: {err}"
       );
   }
   ```

   Use whatever `use` items the file already has; `camel_api::StreamBody` is
   available (`camel-api` is already a dependency) and `tokio-stream` is
   already a dev-dependency (`tokio-stream = { workspace = true }`,
   Cargo.toml:53) — reuse it, add NO new dependencies. The `Bytes` element
   type is not imported: annotate the result type
   (`Ok::<_, camel_component_api::CamelError>("<a/>".into())`) and let
   `StreamBody`'s `BoxStream<'static, Result<Bytes, CamelError>>` field type
   infer it.
3. In the same file add:

   ```rust
   #[tokio::test]
   async fn protobuf_invalid_payload_stays_validation_error() {
       let f = proto_file();
       let ep = protobuf_endpoint(f.path(), "");
       let producer = ep.create_producer(rt(), &ProducerContext::new()).unwrap();
       let exchange = Exchange::new(Message::new(camel_component_api::Body::Json(
           serde_json::json!({"name": 123}), // name is string; wrong scalar type
       )));
       let err = producer
           .oneshot(exchange)
           .await
           .expect_err("a descriptor-violating payload must fail validation");
       assert!(
           matches!(&err, CamelError::ValidationError(_)),
           "a genuine validation failure must stay ValidationError, got: {err}"
       );
       assert!(
           err.to_string().contains("protobuf validation failed"),
           "got: {err}"
       );
   }
   ```

**Tests:**
- `protobuf_unsupported_body_variant_is_processor_error`: compiled protobuf
  endpoint via `proto_file()` + `protobuf_endpoint` (existing helpers in the
  same file) → `producer.oneshot` with `Body::Stream` built as in step 2 →
  assert `matches!(err, CamelError::ProcessorError(_))`, message contains
  `stream_cache` and `requires Body::Json, Body::Text, or Body::Bytes`.
  Command: `cargo test -p camel-component-validator --lib
  protobuf_unsupported_body_variant_is_processor_error`. Expected: fails
  before step 1 (err is `ValidationError`), passes after.
- `protobuf_invalid_payload_stays_validation_error`: same helpers → act with
  `Body::Json({"name": 123})` → assert `matches!(err,
  CamelError::ValidationError(_))` and message contains `protobuf validation
  failed`. Command: `cargo test -p camel-component-validator --lib
  protobuf_invalid_payload_stays_validation_error`. Expected: passes before
  and after step 1 (no regression).

**Acceptance:**
- `cargo test -p camel-component-validator --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-validator --all-targets -- -D warnings`
  exits 0.
- `grep -c "protobuf validator requires Body::Json, Body::Text, or
  Body::Bytes; a stream body must be converted first (stream_cache)"
  crates/components/camel-validator/src/compiled.rs` prints 1.

- [x] 1.1

### Task 1.2: XSD conflated split pinned at unit level (rc-wnrum evidence)

**Files:**
- `crates/components/camel-validator/src/compiled.rs` (modified — `#[cfg(test)] mod tests` only)

**Steps:**
1. In the existing `#[cfg(test)] mod tests` of compiled.rs, add these three
   tests (the arrangement copies
   `xsd_bridge_register_error_propagates_on_validate`, which sits in the
   same module: temp `.xsd` file, `ValidatorConfig` with `SchemaType::Xml`,
   `Arc::new(MockBridge)`, `CompiledValidator::compile`, then
   `.validate(&Body::Xml(...))`):

   ```rust
   #[tokio::test]
   async fn xsd_document_rejection_is_processor_error_while_bridge_conflates() {
       use std::io::Write;
       let mut schema = tempfile::Builder::new().suffix(".xsd").tempfile().unwrap();
       schema.write_all(b"<xs:schema/>").unwrap();

       let cfg = ValidatorConfig {
           schema_path: schema.path().to_path_buf(),
           schema_type: SchemaType::Xml,
           message: None,
           max_payload_bytes: None,
           schema_cache_max_entries: DEFAULT_SCHEMA_CACHE_MAX_ENTRIES,
           fail_on_null_body: true,
           header_name: None,
           fail_on_null_header: true,
           validate_formats: DEFAULT_VALIDATE_FORMATS,
           schema_aliases: BTreeMap::new(),
       };
       let bridge = Arc::new(MockBridge {
           register_err: None,
           // Collector-path shape the Java bridge emits for a document the
           // XSD schema rejects (VALIDATION_FAILED, shared with parser faults).
           validate_err: Some(ValidatorError::validation(
               "XSD validation failed:\n1:4: element 'x' not allowed".to_string(),
           )),
       });
       let compiled =
           CompiledValidator::compile(&cfg, bridge).expect("compile should succeed");

       let err = compiled
           .validate(&Body::Xml("<a/>".to_string()))
           .await
           .expect_err("a rejected document must fail validation");
       assert!(
           matches!(err, CamelError::ProcessorError(_)),
           "document rejection shares VALIDATION_FAILED with parser faults, \
            so it must stay ProcessorError (500), got: {err}"
       );
       assert!(
           err.to_string().contains("XSD validation failed"),
           "the processor error must carry the bridge message: {err}"
       );
   }

   #[tokio::test]
   async fn xsd_parser_fault_is_processor_error_conflated_with_rejection() {
       use std::io::Write;
       let mut schema = tempfile::Builder::new().suffix(".xsd").tempfile().unwrap();
       schema.write_all(b"<xs:schema/>").unwrap();

       let cfg = ValidatorConfig {
           schema_path: schema.path().to_path_buf(),
           schema_type: SchemaType::Xml,
           message: None,
           max_payload_bytes: None,
           schema_cache_max_entries: DEFAULT_SCHEMA_CACHE_MAX_ENTRIES,
           fail_on_null_body: true,
           header_name: None,
           fail_on_null_header: true,
           validate_formats: DEFAULT_VALIDATE_FORMATS,
           schema_aliases: BTreeMap::new(),
       };
       let bridge = Arc::new(MockBridge {
           register_err: None,
           // The Java SAXException path emits the same kind with a
           // "VALIDATION_ERROR: " message prefix; it must stay in the 5xx class.
           validate_err: Some(ValidatorError::Validation(
               "VALIDATION_ERROR: parser setup failed".to_string(),
           )),
       });
       let compiled =
           CompiledValidator::compile(&cfg, bridge).expect("compile should succeed");

       let err = compiled
           .validate(&Body::Xml("<a/>".to_string()))
           .await
           .expect_err("a parser fault must fail validation");
       assert!(
           matches!(err, CamelError::ProcessorError(_)),
           "a parser/setup fault must not be reclassified to a 4xx, got: {err}"
       );
   }

   #[tokio::test]
   async fn xsd_unsupported_variant_is_processor_error() {
       use std::io::Write;
       let mut schema = tempfile::Builder::new().suffix(".xsd").tempfile().unwrap();
       schema.write_all(b"<xs:schema/>").unwrap();

       let cfg = ValidatorConfig {
           schema_path: schema.path().to_path_buf(),
           schema_type: SchemaType::Xml,
           message: None,
           max_payload_bytes: None,
           schema_cache_max_entries: DEFAULT_SCHEMA_CACHE_MAX_ENTRIES,
           fail_on_null_body: true,
           header_name: None,
           fail_on_null_header: true,
           validate_formats: DEFAULT_VALIDATE_FORMATS,
           schema_aliases: BTreeMap::new(),
       };
       let bridge = Arc::new(MockBridge {
           register_err: None,
           validate_err: None,
       });
       let compiled =
           CompiledValidator::compile(&cfg, bridge).expect("compile should succeed");

       let err = compiled
           .validate(&Body::Json(serde_json::json!({})))
           .await
           .expect_err("a JSON body is not a consumable XSD body");
       assert!(
           matches!(err, CamelError::ProcessorError(_)),
           "an unconsumable XSD body must stay a processor error, got: {err}"
       );
       assert!(
           err.to_string().contains("Body::Xml"),
           "the XSD message must name Body::Xml: {err}"
       );
   }
   ```

   `ValidatorConfig`, `SchemaType`, `DEFAULT_SCHEMA_CACHE_MAX_ENTRIES`,
   `DEFAULT_VALIDATE_FORMATS`, `MockBridge`, and `ValidatorError` are
   already in scope of that test module (`use` items at its top); add
   nothing new.
2. Run the full lib test suite to confirm no existing test regressed
   (in particular `xsd_bridge_register_error_propagates_on_validate` still
   asserts `CamelError::Config`).

**Tests:**
- `xsd_document_rejection_is_processor_error_while_bridge_conflates`:
  MockBridge returning `ValidatorError::validation("XSD validation
  failed:\n1:4: element 'x' not allowed")` → validate
  `Body::Xml("<a/>")` → assert
  `matches!(err, CamelError::ProcessorError(_))` and message contains
  `XSD validation failed`. Command: `cargo test -p
  camel-component-validator --lib
  xsd_document_rejection_is_processor_error_while_bridge_conflates`.
  Expected: passes (pins unchanged code).
- `xsd_parser_fault_is_processor_error_conflated_with_rejection`:
  MockBridge returning `ValidatorError::Validation("VALIDATION_ERROR:
  parser setup failed")` → validate `Body::Xml("<a/>")` → assert
  `matches!(err, CamelError::ProcessorError(_))`. Command: `cargo test -p
  camel-component-validator --lib
  xsd_parser_fault_is_processor_error_conflated_with_rejection`.
  Expected: passes (pins unchanged code).
- `xsd_unsupported_variant_is_processor_error`: MockBridge with
  `validate_err: None` → validate `Body::Json({})` → assert
  `matches!(err, CamelError::ProcessorError(_))` and message contains
  `Body::Xml`. Command: `cargo test -p camel-component-validator --lib
  xsd_unsupported_variant_is_processor_error`. Expected: passes (pins
  unchanged code).

**Acceptance:**
- `cargo test -p camel-component-validator --lib` exits 0.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-validator --all-targets -- -D warnings`
  exits 0.

- [x] 1.2

### Task 1.3: HTTP-status proofs — protobuf harness route + XSD injected-bridge module

**Files:**
- `crates/components/camel-validator/tests/http_status.rs` (modified)
- `crates/components/camel-validator/src/component.rs` (modified — one `#[cfg(test)]` mod declaration)
- `crates/components/camel-validator/src/component/xsd_http_status_tests.rs` (new)

**Steps:**
1. In `tests/http_status.rs`, add a proto schema helper next to the existing
   `write_schema()`:

   ```rust
   /// Minimal protobuf schema requiring a string `name` and int32 `age`.
   const PROTO_PERSON: &[u8] = br#"
   syntax = "proto3";
   package test.v1;
   message Person {
     string name = 1;
     int32 age = 2;
   }
   "#;

   fn write_proto() -> tempfile::NamedTempFile {
       use std::io::Write;
       let mut file = tempfile::Builder::new()
           .suffix(".proto")
           .tempfile()
           .expect("create temp proto");
       file.write_all(PROTO_PERSON).expect("write temp proto");
       file
   }
   ```

2. In the same file add the test (reuse `stage_listener`, `post_json`, and
   the boot pattern of `boot_routes` — build the context inline in the test
   because the route set differs):

   ```rust
   /// Regression proof for validator-error-boundary: an `http ->
   /// validator(protobuf)` route without a conversion step used to answer
   /// 400 (ValidationError) for the unconverted stream; it must answer the
   /// 5xx class (plain `Internal Server Error` fallback body). The
   /// converted paths keep 200 / 400.
   #[tokio::test(flavor = "multi_thread")]
   async fn protobuf_unconverted_stream_answers_500_and_converted_body_flows() {
       let port = stage_listener().await;
       let proto = write_proto();
       let yaml = format!(
           r#"
   routes:
     - id: pb-nostream
       from: "http://127.0.0.1:{port}/nostream"
       steps:
         - to: "validator:{proto}?message=test.v1.Person"
     - id: pb-valid
       from: "http://127.0.0.1:{port}/valid"
       steps:
         - stream_cache: true
         - to: "validator:{proto}?message=test.v1.Person"
     - id: pb-invalid
       from: "http://127.0.0.1:{port}/invalid"
       steps:
         - stream_cache: true
         - to: "validator:{proto}?message=test.v1.Person"
   "#,
           port = port,
           proto = proto.path().display()
       );
       // Boot: exactly the boot_routes body of this file, adapted to the
       // three-route YAML above:
       let mut ctx = CamelContext::builder()
           .build()
           .await
           .expect("build context");
       ctx.register_component(ValidatorComponent::new());
       ctx.register_component(HttpComponent::new());
       for def in parse_yaml(&yaml).expect("parse route YAML") {
           ctx.add_route_definition(def).await.expect("add route");
       }
       ctx.start().await.expect("start context");

       let valid_body = br#"{"name":"Ann","age":1}"#;
       let nostream = post_json(port, "/nostream", valid_body).await;
       assert_eq!(
           nostream.status, 500,
           "unconverted stream must answer the 5xx class, body: {}",
           String::from_utf8_lossy(&nostream.body)
       );
       assert_eq!(
           String::from_utf8_lossy(&nostream.body),
           "Internal Server Error",
           "the 500 fallback body is plain text, no JSON code"
       );

       let valid = post_json(port, "/valid", valid_body).await;
       assert_eq!(
           valid.status, 200,
           "a converted valid body must pass, body: {}",
           String::from_utf8_lossy(&valid.body)
       );

       let invalid = post_json(port, "/invalid", br#"{"name":123}"#).await;
       assert_eq!(
           invalid.status, 400,
           "a descriptor-violating payload must answer 400, body: {}",
           String::from_utf8_lossy(&invalid.body)
       );
       let invalid_json: serde_json::Value = serde_json::from_slice(&invalid.body)
           .expect("400 body must be the JSON error reply");
       assert_eq!(
           invalid_json["error"], "validation_error",
           "400 body must carry the validation_error code, got: {}",
           String::from_utf8_lossy(&invalid.body)
       );

       // ctx.stop().await.expect("stop context"); as in the existing tests.
   }
   ```

   The final line of the test body is the real statement
   `ctx.stop().await.expect("stop context");` (not a comment) — `ctx` is
   the mutable binding from the boot block, so no `unused_mut` warning.

   If the protobuf descriptor compile needs the embedded-asset registry step
   at route build, keep the temp file alive for the whole test (bind it like
   the existing `schema` parameter) — the route URI embeds the path.
3. In `src/component.rs`, add at the end of the file (inside nothing — a
   top-level declaration in the `component` module so the child can see
   `ValidatorComponent::with_xsd_bridge`):

   ```rust
   #[cfg(test)]
   #[path = "component/xsd_http_status_tests.rs"]
   mod xsd_http_status_tests;
   ```

4. Create `src/component/xsd_http_status_tests.rs` with
   `xsd_pinned_split_status_proof`: a `RecordingBridge` implementing
   `XsdBridge` (`async_trait`, same signatures as `MockBridge` in
   compiled.rs tests): `register` returns `Ok("xsd-mock".to_string())`;
   `validate` records `doc_bytes` into `Arc<std::sync::Mutex<Vec<Vec<u8>>>>`
   and then branches on the bytes — bytes containing `reject-doc` return
   `Err(ValidatorError::validation("XSD validation failed:\n1:1 bad"))`
   (pass the literal directly — the constructor takes `impl Into<String>`,
   an extra `.into()` fails E0283), bytes containing `engine-doc` return
   `Err(ValidatorError::Transport { message: "bridge down".to_string(),
   source: None })`, otherwise `Ok(())`. Build
   `ValidatorComponent::with_xsd_bridge(Arc::new(bridge))` — the private
   `#[cfg(test)]` constructor — plus `HttpComponent::new()` into a
   `CamelContext`, then three YAML routes on one staged port. The staging
   and raw-HTTP helpers live in `tests/http_status.rs` and are NOT
   importable from the lib test build, so reimplement the two small helpers
   locally in this module with the same bodies as there: `stage_listener`
   (bind `127.0.0.1:0`, stage via
   `camel_component_http::ServerRegistry::global().stage_listener(listener).await`)
   and a raw HTTP/1.1 POST that writes head+body, reads to EOF inside a
   timeout, parses the status line (5s connect / 10s response timeouts),
   with `Content-Type: application/xml`. ALL THREE routes carrying
   `stream_cache: true` before the validator step, each with its own
   `.xsd` temp schema file (extension inference maps `.xsd` to
   `SchemaType::Xml`, no query param needed — config.rs
   `detect_type_from_extension`):

   - `/xsd-reject`: POST `<reject-doc/>` → assert status 500 and body is
     exactly `Internal Server Error`;
   - `/xsd-engine`: POST `<engine-doc/>` → assert status 500 and body is
     exactly `Internal Server Error`;
   - `/xsd-ok`: POST `<ok-doc/>` → assert status 200.
   After the requests, assert the recorded receipts contain all three
   posted documents (an unrelated wiring fault — registration or launch
   failure — must not be able to satisfy the 500 assertions).

   Then `ctx.stop().await`.
5. Run `cargo test -p camel-component-validator` (the AGENTS.md lane
   command): runs the lib suite AND `tests/http_status.rs` including the
   existing mission-658 tests `validation_error_from_the_validator_answers_400`
   and `processor_error_from_the_validator_answers_500`, which must still
   pass (spec scenarios "validation error answers 400" and "processor error
   answers 500" stay covered).

**Tests:**
- `protobuf_unconverted_stream_answers_500_and_converted_body_flows`: staged
  listener + three live routes (no `stream_cache` on `/nostream`) → POST
  valid body to all three + violating body to `/invalid` → assert 500 with
  body `Internal Server Error` on `/nostream`, 200 on `/valid`, 400 with
  `validation_error` body on `/invalid`. Command: `cargo test -p
  camel-component-validator --test http_status
  protobuf_unconverted_stream_answers_500_and_converted_body_flows`.
  Expected: `/nostream` assertion fails before Task 1.1 (answers 400),
  passes after.
- `xsd_pinned_split_status_proof`: `with_xsd_bridge(RecordingBridge)` +
  three `stream_cache` XSD routes → POST the three documents → assert
  500 / 500 / 200 and all three documents recorded as received. Command:
  `cargo test -p camel-component-validator --lib xsd_pinned_split_status_proof`.
  Expected: passes (pins unchanged code).

**Acceptance:**
- `cargo test -p camel-component-validator` exits 0 (lib + `http_status`
  integration test, existing mission-658 tests included).
- `cargo test -p camel-component-http` exits 0 (status mapping proof lives
  there; no change expected — regression guard only).
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-validator -p camel-component-http
  --all-targets -- -D warnings` exits 0.
- `src/component/xsd_http_status_tests.rs` exists and is declared only from
  `src/component.rs` (grep `mod xsd_http_status_tests` over
  `src/**.rs` prints only the component.rs declaration).

- [x] 1.3
