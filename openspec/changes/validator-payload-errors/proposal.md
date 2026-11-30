# Proposal: validator-payload-errors

## Why

The `validator:` component answers the same user mistake with two different
HTTP statuses depending on the schema type. A JSON or YAML body that fails to
decode, or that the schema rejects, raises `CamelError::ProcessorError`
(`crates/components/camel-validator/src/compiled.rs:593-647`), which the shared
transport mapping turns into HTTP 500. The protobuf path
(`compiled.rs:654-686`) raises `CamelError::ValidationError`, which the same
mapping turns into HTTP 400. A malformed request is therefore reported as a
server fault for JSON and YAML but as a client fault for protobuf (bd
`rc-fqaqg`, RC-03).

## What Changes

- JSON Schema payload failures become `CamelError::ValidationError`:
  - body bytes are not JSON;
  - the decoded value is rejected by the schema (including a non-object value
    against an object schema).
- YAML Schema payload failures become `CamelError::ValidationError`:
  - the body is not valid YAML;
  - YAML to JSON conversion fails;
  - the schema rejects the document.
- Unsupported body variants stay `CamelError::ProcessorError` for JSON and
  YAML: the HTTP consumer always delivers `Body::Stream`, so an unconverted
  route is a wiring fault, not a client payload fault (bd follow-up filed).
- The existing violation text and the offending `at <instance_path>` suffix
  are preserved; only the error variant (and therefore the `Display` prefix)
  changes.
- The failure boundary is stated in `design.md`: for the JSON, YAML, and
  protobuf types, request payload and schema-rejection faults are
  `ValidationError`; the validator's own engine, configuration, policy, and
  unconsumable body-shape faults stay `ProcessorError`; route-build schema
  faults stay `EndpointCreationFailed`. XSD keeps its current mapping.
- A new delta spec adds the JSON/YAML sibling requirements next to the
  protobuf requirement and pins the client-visible status through the shared
  transport mapping.

Explicitly excluded: the protobuf path (already correct, the mapping
reference), the HTTP mapping itself, `camel-api` / `camel-core`, XSD behavior,
and any new external dependency. The only new Cargo edge is a test-only
workspace dev-dependency on `camel-component-http` so the 400/500 proof can
drive the real HTTP consumer.

## Acceptance criteria

- `json_schema_rejection_is_a_validation_error` passes and fails before the
  production change.
- `yaml_schema_rejection_is_a_validation_error` passes.
- `body_that_is_not_json_is_a_validation_error` passes.
- `internal_schema_fault_stays_a_processor_error` passes.
- `validation_error_from_the_validator_answers_400` passes through the real
  HTTP consumer and asserts status 400 with the `validation_error` body code.
- A `ProcessorError` from the same component answers 500 through the same
  consumer.
- `openspec validate validator-payload-errors --type change --json` is clean.
- The mission gate list records exit 0 for every gate.

## Risk budget

Acceptable: a behavior change limited to the error variant for JSON/YAML
payload and schema-rejection faults, plus a test-only dev-dependency.
Out of bounds: touching the protobuf path, the shared HTTP mapping,
`camel-api`/`camel-core`, XSD semantics, or adding a third-party crate.
