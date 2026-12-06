# Proposal: validator-error-boundary

## Why

`HttpConsumer` always delivers `Body::Stream`. An `http -> validator(protobuf)`
route without a conversion step (`stream_cache`) hits the protobuf
unsupported-variant arm, which maps to `CamelError::ValidationError` — and the
shared transport mapping answers **400 for every request, including valid
ones**. A route-wiring fault is blamed on the client. Mission 658
(`validator-payload-errors`, rc-fqaqg) fixed exactly this class for JSON/YAML
and left protobuf out of scope.

The same audit shows the XSD arm cannot meet the rule from the other side
today: a document that fails the XSD schema answers **500**, and the probe
(below, and in `design.md`) shows why — the xml bridge reports document
rejection and parser/setup faults under the SAME
`BridgeError.Kind.VALIDATION_FAILED`, so a Rust-side realignment would also
promote engine faults to 400. This change pins the existing mapping with
tests and a spec sentence, and records the bridge-kind separation as the
realignment precondition (follow-up bd).

Boundary rule this change pins (both bd issues):

> document rejection = `ValidationError` (400); engine, registration, wiring,
> or policy fault = `ProcessorError` or `Config` (5xx).

## What Changes

- `crates/components/camel-validator/src/compiled.rs` `validate_protobuf`:
  the unsupported-variant arm maps to `CamelError::ProcessorError` with a
  one-line message naming the required body variants and the `stream_cache`
  conversion. Validation-failure paths are untouched.
- `crates/components/camel-validator/src/compiled.rs` `validate_xml`:
  **unchanged code** — the existing split (document rejection
  `ProcessorError`, registration `Config`) is pinned by tests because the
  bridge protocol conflates document rejection with parser faults; the
  realignment is gated on a bridge kind separation (follow-up bd).
- Tests: protobuf unsupported-variant (now `ProcessorError`), protobuf
  invalid payload (still `ValidationError`), XSD document rejection and
  parser fault (both pinned `ProcessorError` with the conflation recorded),
  a live HTTP-status proof for the protobuf arm, and a live HTTP-status
  proof of the pinned XSD split via the `#[cfg(test)]` bridge-injection
  seam.
- Spec: MODIFIED "Validator failure boundary and transport status" in
  `openspec/specs/validator-component`, removing the two mission-658
  transitional sentences and extending the boundary to all four schema types.

Explicitly excluded: `Body` semantics, the descriptor reload path, the
validator config surface, any other crate, CI workflows.

## Acceptance criteria

- `protobuf_unsupported_body_variant_is_processor_error`: `Body::Stream` on a
  compiled protobuf validator yields `CamelError::ProcessorError` whose
  message names the conversion (`stream_cache`).
- `protobuf_invalid_payload_stays_validation_error`: a descriptor-violating
  payload still yields `CamelError::ValidationError`.
- `xsd_document_rejection_is_processor_error_while_bridge_conflates` /
  `xsd_parser_fault_is_processor_error_conflated_with_rejection`: the
  MockBridge unit tests pin the existing conflated split; registration→
  `Config` and engine faults→`ProcessorError` are already covered.
- HTTP-status proofs: `http -> validator(protobuf)` without `stream_cache`
  answers 500 with body `Internal Server Error` (not 400); with
  `stream_cache` a valid body answers 200 and an invalid payload answers 400
  with `validation_error`. The pinned XSD split is proven live through the
  `#[cfg(test)]` `with_xsd_bridge` seam (child module of `component`):
  document rejection 500, engine fault 500, accepted document 200 — every
  XSD route carries `stream_cache` and the fake records receipt of each
  posted document, so an unrelated wiring fault cannot satisfy a 500
  assertion.
- `openspec validate validator-error-boundary --type change --json` is clean.

## Risk budget

Small, surgical, single crate; the only Rust code change is the protobuf
catch-all arm. The XSD mapping code is deliberately untouched (evidence in
`design.md` §B); its risk is borne by tests instead. Error message text
changes are operator-visible but additive in detail.

Affected crates: `camel-component-validator` only.
bd: `rc-qw2wf` (bug), `rc-wnrum` (task).
