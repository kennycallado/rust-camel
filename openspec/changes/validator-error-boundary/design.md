# Design: validator-error-boundary

## Approach

Two code sites are touched — one production mapping (the protobuf catch-all
arm) and the boundary spec delta; the XSD mapping code is deliberately
untouched (§B). Behavioral probes were run against the tree at
`daa76ad64` before this design (evidence below); no further investigation is
deferred to implementation.

### A. Protobuf unsupported-variant arm (`rc-qw2wf`)

`validate_protobuf`'s catch-all arm currently returns
`CamelError::ValidationError("protobuf validator requires Body::Json, Body::Text, or Body::Bytes")`
→ 400 for a wiring fault. Change it to `CamelError::ProcessorError` with the
exact one-line message:

```
protobuf validator requires Body::Json, Body::Text, or Body::Bytes; a stream body must be converted first (stream_cache)
```

This matches the JSON wording shape (`ProcessorError`, accepted variants
named) and adds the actionable conversion, as the order requires. (YAML is
the same error class but accepts only `Body::Text`, so its message lists a
single variant — the protobuf message follows the JSON multi-variant shape
because protobuf accepts three.) Every `ValidationError` path inside
`validate_protobuf` (serde failures, UTF-8 failures, descriptor mismatches)
is untouched.

### B. XSD boundary decision (`rc-wnrum`): PIN, do not realign yet

**Decision: the current split does NOT match the ideal rule, and it cannot be
realigned safely inside `camel-component-validator` alone. This change pins
the existing mapping, proves it, and records the realignment precondition.**
Evidence (probe at `daa76ad64`, verified in source):

- `validate_xml` maps every bridge error through
  `ValidatorError::to_processor_error()` (compiled.rs:590), so document
  rejection answers 500.
- The xml bridge reports document rejection AND parser/setup faults under the
  SAME `BridgeError.Kind.VALIDATION_FAILED`:
  `bridges/xml/src/main/java/org/rustcamel/xmlbridge/XsdValidatorService.java`
  — the error-collector path (genuine document rejection, :427-435) and the
  `catch (SAXException)` path (:445-454, parser setup/run failure) both build
  `error(VALIDATION_FAILED, ...)`.
- The Rust client checks `response.error` first (xsd_bridge.rs:691-692), so
  both paths arrive as `ValidatorError::Validation` via `from_bridge_error`
  (error.rs `Kind::ValidationFailed => Validation`). The `response.valid ==
  false` fallback at :704 covers the same rejection semantics defensively.
- Therefore a `Validation -> ValidationError` projection would also promote
  parser-setup engine faults to HTTP 400 — the exact boundary violation the
  order's reviewer-refusal list forbids (a fault that is not the request's
  must not blame the client). Message-text sniffing
  (`"VALIDATION_ERROR: "` prefix vs collector message) is the only remaining
  discriminator and is explicitly rejected as fragile provenance inference.
- Registration faults already map to `Config` (compiled.rs:574) — correct.
  Engine/policy faults (`Transport`, `CompilationFailed`,
  `PayloadTooLarge`) already end as `ProcessorError` — correct.

**Mission-order tension, recorded for the merge gate.** The order's part-B
branch "If it does not, align it the same way" conflicts, under the probed
facts, with the order's own refusal rule (reviewers must refuse fixes that
misplace fault blame) and its blast-radius limits (bridge/Java and release
tooling are out of scope; gates carry no Java build). PIN is the only
outcome that keeps every fault in the correct class inside this mission's
authorized scope; it knowingly retains the not-ideal 500 status for XSD
document rejection until the bridge separates the kinds. The decision, its
evidence, and this tension are recorded in the park JSON for merge-gate
review; if the owner rejects the PIN exception, the sequence is a bridge
kind-separation mission first, then a realignment mission reusing this
change's proof tests.

Realignment precondition (follow-up bd, `discovered-from: rc-wnrum`, filed
at park time): the bridge must emit a distinct kind (e.g. `INTERNAL`) for
parser/setup faults — `Kind::Internal` already exists in the proto enum, so
the Rust mapping needs no change — plus a bridge release so the prebuilt
binary CI tests against carries it. Once `Validation` means document
rejection only, `validate_xml` can project it to `ValidationError` (400) in
a small follow-up mission reusing this change's proof tests, which are
written so the flip is a one-line change plus test-assertion updates.

### Test plan

Unit (in-crate, no infra):

- `protobuf_unsupported_body_variant_is_processor_error`
  (component_protobuf_tests.rs, supersedes the current
  `protobuf_unsupported_body_variant_rejected` which pins the buggy mapping):
  arrange a compiled protobuf endpoint, act with `Body::Stream`
  (construction pattern: `camel-api/src/body.rs:57` doc example), assert
  `matches!(err, CamelError::ProcessorError(_))` and the message contains
  `stream_cache`.
- `protobuf_invalid_payload_stays_validation_error`: wrong scalar type
  payload (pattern of `protobuf_wrong_scalar_type_rejected`, :136) →
  `matches!(err, CamelError::ValidationError(_))`.
- `xsd_document_rejection_is_processor_error_while_bridge_conflates`:
  `MockBridge` (exists in compiled.rs tests, has `validate_err`) returning
  `ValidatorError::validation(...)` shaped like the real collector message →
  `matches!(err, CamelError::ProcessorError(_))`, pinning the conflated
  mapping (document rejection shares `VALIDATION_FAILED` with parser faults;
  see §B).
- `xsd_parser_fault_is_processor_error_conflated_with_rejection`: MockBridge
  returning `ValidatorError::Validation("VALIDATION_ERROR: ...")` (the Java
  SAXException shape) → `ProcessorError` — proving both conflated paths stay
  in the 5xx class.
- Engine fault → `ProcessorError` and registration → `Config` are already
  pinned by existing tests (compiled.rs:1060 transport-fault test,
  `xsd_bridge_register_error_propagates_on_validate` at :770); no new tests.

HTTP-status proofs (`tests/http_status.rs` harness pattern: staged listener,
raw HTTP/1.1 client, one port, real `HttpConsumer`):

- Protobuf, in `tests/http_status.rs`:
  `protobuf_unconverted_stream_answers_500_and_converted_body_flows`: a
  `.proto` temp file (`proto_file` pattern), three routes on one port —
  `/nostream` without `stream_cache` (assert status 500 and body exactly
  `Internal Server Error` — the 500 fallback body per
  `pipeline_error_to_reply`; asserting a `processor_error` code would be
  wrong, the fallback emits plain text), `/valid` with `stream_cache` and a
  descriptor-valid JSON body (assert 200), `/invalid` with `stream_cache`
  and a descriptor-violating body (assert 400 and `validation_error` code).
  The 500-not-400 assertion is the regression catch: before the fix this
  route answered 400.
- XSD, in a `#[cfg(test)]` **child module of `component`** (the seam
  `ValidatorComponent::with_xsd_bridge` is private to `component.rs`, so
  only its descendants can call it — the lib-level test modules
  (`bridge_client_test`, `component_protobuf_tests`, `protobuf_reload_tests`)
  are wired at lib.rs and cannot; declare the module inside component.rs,
  e.g. `#[cfg(test)] #[path = "component/xsd_http_status_tests.rs"]
  mod xsd_http_status_tests;`; `camel-component-http` is already available
  as the mission-658 test-only dev-dependency):
  `xsd_pinned_split_status_proof`: routes sharing one staged port, one
  injected fake `XsdBridge` that branches on the posted document and records
  receipt. Every route carries `stream_cache` so the XSD body is a consumed
  variant. Document-rejection route (fake returns
  `ValidatorError::validation` after receipt) asserts 500; engine-fault
  route (fake returns a `Transport` fault after receipt) asserts 500;
  accepted route (fake accepts after receipt) asserts 200. Receipt
  assertion is mandatory: without it, an unrelated wiring fault (e.g. a
  registration or launch failure) could satisfy a 500 assertion. When the
  bridge kind separation lands, this test flips with the one-line
  realignment.

The XSD live-native-bridge path stays CI-owned (`xml_bridge_validator_test`
docker lane, prebuilt bridge); no docker test is added (camel-test is out of
scope per the order).

## Affected crates

- `camel-component-validator`: the two mappings + tests. No other crate.

## Architecture boundaries

Component-layer only (`camel-component-validator` stays a leaf behind
`camel-component-api` error types). No `camel-api` `Body` changes, no DSL
changes, no transport changes: the fix routes existing `CamelError` variants
through the already-proven shared transport mapping
(`pipeline_error_to_reply`). The hexagonal boundary test suite
(`hexagonal_architecture_boundaries_test`) is unaffected.

## Alternatives considered

- **Reclassify at the HTTP layer** (map wiring-fault messages to 500 by
  string inspection): rejected — string-matched status mapping is fragile and
  splits the boundary across crates.
- **New dedicated `CamelError` variant** for wiring faults: rejected —
  `ProcessorError` already carries the 5xx semantics and mission 658 pinned
  it for the identical JSON/YAML case; a new variant would ripple the
  transport mapping.
- **Pin XSD as-is** (document rejection stays 500): **CHOSEN, with
  evidence.** The first draft realigned `Validation -> ValidationError`, but
  the probe showed the bridge protocol conflates document rejection with
  parser/setup faults under one `VALIDATION_FAILED` kind, so the projection
  would promote engine faults to 400. PIN preserves the 5xx class for engine
  faults while knowingly retaining the wrong status (500) for document
  rejection until the bridge separates the kinds; the separation is recorded
  as the realignment precondition (follow-up bd) and the order tension is
  disclosed for merge-gate review (§B).

Single-phase change: one coherent slice, no `## Phases` section.
