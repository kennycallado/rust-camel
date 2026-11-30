# validator-component Specification

## Purpose

Define the normative contract for the `validator:` component's schema
validation producers: the accepted schema types and URI options, route-build
failure behavior, and per-exchange validation semantics for the protobuf, JSON
Schema, and YAML Schema schema types.

## ADDED Requirements

### Requirement: JSON Schema validation semantics

The JSON Schema validator SHALL accept `Body::Json` as the primary form plus
`Body::Text` and `Body::Bytes` parsed as JSON. It SHALL reject a body that is
not valid JSON and a document the compiled schema rejects with a validation
error (`CamelError::ValidationError`), which the shared transport mapping turns
into HTTP 400. The rejection SHALL include the upstream schema-violation text
and the offending instance path. A decoded value that is not an object SHALL
fail through the same validation-error path when the schema rejects it; the
component SHALL NOT impose an unconditional object-shape check that overrides
the schema. An unsupported body variant SHALL stay
`CamelError::ProcessorError`, because a body shape the endpoint cannot consume
is a route-wiring fault rather than a client payload fault. The
`maxPayloadBytes` option SHALL keep the unchanged payload-too-large path, and
`headerName`, `failOnNullBody`, and `failOnNullHeader` SHALL apply unchanged.

#### Scenario: JSON schema rejection is a validation error

- **GIVEN** a compiled JSON Schema requiring an integer at `/x`
- **WHEN** a JSON body with a string at `/x` is validated
- **THEN** validation fails with `CamelError::ValidationError` carrying the
  upstream violation text and `at /x`

#### Scenario: body that is not JSON is a validation error

- **GIVEN** a compiled JSON Schema and a `Body::Text` body that is not JSON
- **WHEN** it is validated
- **THEN** validation fails with `CamelError::ValidationError`

#### Scenario: non-object payload against an object schema is a validation error

- **GIVEN** a compiled JSON Schema declaring `type: object`
- **WHEN** a JSON array or scalar body is validated
- **THEN** validation fails with `CamelError::ValidationError` and the
  instance path reported by the schema engine

#### Scenario: valid JSON body passes unchanged

- **GIVEN** a compiled JSON Schema and a body that satisfies it
- **WHEN** it is validated
- **THEN** the exchange passes and the body is unchanged

### Requirement: YAML Schema validation semantics

The YAML Schema validator SHALL accept `Body::Text`. It SHALL reject a body
that is not valid YAML, a body that cannot be converted to JSON, and a document
the compiled schema rejects with a validation error
(`CamelError::ValidationError`), which the shared transport mapping turns into
HTTP 400. The rejection SHALL include the upstream schema-violation text and
the offending instance path. An unsupported body variant SHALL stay
`CamelError::ProcessorError` for the same route-wiring reason as the JSON
validator. The `maxPayloadBytes` option SHALL keep the unchanged
payload-too-large path, and `headerName`, `failOnNullBody`, and
`failOnNullHeader` SHALL apply unchanged.

#### Scenario: YAML schema rejection is a validation error

- **GIVEN** a compiled YAML Schema requiring an integer at `/x`
- **WHEN** a YAML body with a string at `/x` is validated
- **THEN** validation fails with `CamelError::ValidationError` carrying the
  upstream violation text and `at /x`

#### Scenario: body that is not YAML is a validation error

- **GIVEN** a compiled YAML Schema and a `Body::Text` body that is not YAML
- **WHEN** it is validated
- **THEN** validation fails with `CamelError::ValidationError`

#### Scenario: valid YAML body passes unchanged

- **GIVEN** a compiled YAML Schema and a body that satisfies it
- **WHEN** it is validated
- **THEN** the exchange passes and the body is unchanged

### Requirement: Validator failure boundary and transport status

For the JSON Schema, YAML Schema, and protobuf schema types, the validator
component SHALL keep a single boundary between request faults and engine
faults. A payload decode failure or a schema rejection SHALL be
`CamelError::ValidationError`. The validator's own engine, configuration, or
policy faults SHALL stay `CamelError::ProcessorError` (payload-too-large and
other engine failures). For the JSON Schema and YAML Schema types, an
unconsumable body shape SHALL stay `CamelError::ProcessorError`. The protobuf
unsupported-variant mapping SHALL be unchanged by this requirement. A missing
or uncompilable schema discovered at route build SHALL stay
`CamelError::EndpointCreationFailed`. The XSD schema type SHALL keep its
current mapping in this change (validation engine faults `ProcessorError`,
registration faults `Config`). The client-visible status SHALL follow the
variant through the shared transport mapping: a `ValidationError` from this
component answers HTTP 400 with the `validation_error` body code, and a
`ProcessorError` answers HTTP 500.

#### Scenario: validation error from the validator answers 400

- **GIVEN** a live HTTP route whose validator step is preceded by
  `stream_cache` so the request body is materialized
- **WHEN** a schema-rejected JSON body is posted
- **THEN** the shared transport mapping answers HTTP 400 with the
  `validation_error` body code and a message carrying the schema violation
  and `at /x`

#### Scenario: processor error from the validator answers 500

- **GIVEN** a live HTTP route whose validator has a `maxPayloadBytes` limit and
  is preceded by `stream_cache`
- **WHEN** an oversized body is posted
- **THEN** the validator raises `CamelError::ProcessorError` and the shared
  transport mapping answers HTTP 500

#### Scenario: internal schema fault stays a processor error

- **GIVEN** a compiled schema whose engine returns a transport fault during
  validation
- **WHEN** the exchange is validated
- **THEN** the failure stays `CamelError::ProcessorError` and is not
  reclassified as a validation error

#### Scenario: unsupported body variant stays a processor error

- **GIVEN** a JSON or YAML validator and a body variant it cannot consume
- **WHEN** the exchange is validated
- **THEN** the failure stays `CamelError::ProcessorError`, because the
  component does not blame the client for a route-wiring fault

#### Scenario: route-build schema fault stays an endpoint creation error

- **GIVEN** a schema file that is missing or cannot be compiled
- **WHEN** the endpoint is created
- **THEN** creation fails with `CamelError::EndpointCreationFailed`, unchanged
