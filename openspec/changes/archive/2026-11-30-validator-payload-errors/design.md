# Design: validator-payload-errors

## Approach

The boundary rule is one sentence: **for the JSON Schema and YAML Schema
types, a fault attributable to the request payload or to the document's
failure to satisfy the compiled schema is `CamelError::ValidationError`; a
fault attributable to the validator's own engine, configuration, policy, or
to a body shape the endpoint cannot consume stays
`CamelError::ProcessorError`.** Protobuf follows the same payload half (already
implemented); its unsupported-variant arm keeps its current `ValidationError`
mapping pending rc-qw2wf.

The protobuf path already implements the payload half of this rule and is the
reference (`compiled.rs:654-686`): decode failures and descriptor rejections
are `ValidationError`. The JSON and YAML paths are changed to match it. The XSD
path keeps its current mapping (schema rejections reach `ProcessorError` via
`ValidatorError::to_processor_error`, `compiled.rs:590`; registration faults
are `CamelError::Config`, `compiled.rs:571-574`); aligning XSD is out of scope
and gets a bd follow-up. No production code outside
`crates/components/camel-validator/src/compiled.rs` changes.

| Failure class | Site | Before | After |
| --- | --- | --- | --- |
| JSON body text is not JSON | `validate_json` | `ProcessorError` | `ValidationError` |
| JSON body bytes are not JSON | `validate_json` | `ProcessorError` | `ValidationError` |
| JSON Schema rejects the document (includes a non-object value against an object schema) | `validate_json` | `ProcessorError` | `ValidationError` |
| YAML body is not YAML | `validate_yaml` | `ProcessorError` | `ValidationError` |
| YAML to JSON conversion fails | `validate_yaml` | `ProcessorError` | `ValidationError` |
| YAML Schema rejects the document | `validate_yaml` | `ProcessorError` | `ValidationError` |
| Unsupported body variant (JSON/YAML) | `validate_json` / `validate_yaml` | `ProcessorError` | `ProcessorError` (unchanged: HTTP delivers `Body::Stream`; an unconverted route is a wiring fault) |
| Payload exceeds `maxPayloadBytes` | `CompiledValidator::validate` | `ProcessorError` | `ProcessorError` (unchanged) |
| XSD bridge validation engine fault | `validate_xml` | `ProcessorError` | `ProcessorError` (unchanged) |
| XSD bridge registration fault | `validate_xml` | `Config` | `Config` (unchanged) |
| Schema missing or uncompilable at route build | `compile_document` / `compile_xsd` / `compile_protobuf` | `EndpointCreationFailed` | `EndpointCreationFailed` (unchanged) |

The schema-violation message text is unchanged: the upstream validator text
plus `at <instance_path>` from `violation_messages`
(`compiled.rs:687-693`). Only the variant changes, so `Display` moves from
`Processor error: ...` to `Validation failed: ...`; the schema-derived failure
text and the offending instance pointer survive. The existing test
`validation_failure_message_byte_identical` (`compiled.rs:905-922`) pins this:
it changes its prefix expectation to `Validation failed: ` and keeps the
remaining suffix byte-identical.

## Status proof

The client-visible status is decided by
`camel-http::pipeline_error_to_reply` (`crates/components/camel-http/src/lib.rs:3752`,
`ValidationError` arm at line 3784, `ProcessorError` falls to the 500 arm).
That function is private and is exercised only by a live `HttpConsumer`. The
proof therefore boots a real consumer:

- `camel-validator` gains a test-only dev-dependency on
  `camel-component-http` (a workspace crate; no third-party dependency and no
  production edge).
- The test stages a pre-bound `TcpListener` through
  `camel_component_http::ServerRegistry::stage_listener`, builds a
  `CamelContext` route from `http://127.0.0.1:<port>/...` to the validator
  endpoint via the YAML DSL, starts the context, and sends a raw HTTP/1.1
  request with a bounded socket timeout.
- Both routes put `- stream_cache: true` before the validator so the HTTP
  consumer's `Body::Stream` is materialized into `Body::Bytes`; without it the
  validator sees a stream and the test would pass or fail for the wrong
  reason (payload limit is skipped and the unsupported-variant arm fires).
- A schema-rejected JSON body must answer 400 with `{"error":
  "validation_error", ...}` and a message containing the schema violation and
  `at /x`, proving the status comes from schema rejection.
- A body over `maxPayloadBytes` must answer 500
  (`processor_error_from_the_validator_answers_500`), proving the
  `ProcessorError` side through the same mapping and the same component. Use a
  small limit (16 bytes) and a body well below the `stream_cache` threshold so
  the payload-limit arm fires before `stream_cache` can fail.

This is the `validation_error_from_the_validator_answers_400` test plus the
sibling 500 test. Neither asserts the variant alone.

## Affected crates

- `camel-component-validator`: `compiled.rs` error mapping; unit tests in
  `compiled.rs`; a new `tests/http_status.rs` integration test; `Cargo.toml`
  test-only dev-dependency.
- `camel-component-http`: no source change; consumed as a dev-dependency only.
- `openspec/specs/validator-component/`: delta spec under
  `openspec/changes/validator-payload-errors/specs/`.

## Architecture boundaries

The change stays inside the component adapter. The component still depends on
`camel-component-api` ports only; no `camel-core` reference enters production
code (`lint-component-deps`). The shared HTTP mapping is proven, not modified;
`camel-api` and `camel-core` are untouched. The protobuf path is untouched and
remains the reference.

## Alternatives considered

- Change the shared mapping to treat `ProcessorError` as 400: rejected. It
  would misreport genuine server faults and is outside the allowed scope.
- Change the protobuf path to match JSON/YAML: rejected. It is already correct
  and is the reference.
- Reclassify the unsupported-body-variant arm as `ValidationError`: rejected.
  The HTTP consumer always delivers `Body::Stream`; a plain `http → validator`
  route would then answer 400 for every request, valid ones included. That is
  a wiring fault, not a client payload fault.
- Align XSD with the same boundary in this change: rejected as out of scope;
  filed as a bd follow-up.
- Assert the variant only in the validator crate: rejected by the mission and
  by ADR-0096, which requires status proof through the transport mapping.
- Make `pipeline_error_to_reply` public: rejected. A live consumer proves the
  same contract without widening `camel-http`'s API.
- Add an explicit "must be an object" pre-check: rejected. The schema decides
  whether a non-object is valid; an unconditional check would reject schemas
  that legitimately accept arrays or scalars.
