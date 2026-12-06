## MODIFIED Requirements

### Requirement: Validator failure boundary and transport status

For all four schema types (JSON Schema, YAML Schema, protobuf, XSD), the
validator component SHALL keep a single boundary between request faults and
engine faults. For the JSON Schema and YAML Schema types, a payload decode
failure or a schema rejection SHALL be `CamelError::ValidationError`; for
the protobuf type a payload that fails the descriptor SHALL be
`CamelError::ValidationError`. The validator's own engine, configuration,
policy, or route-wiring faults SHALL stay `CamelError::ProcessorError`
(payload-too-large, engine failures, unsupported body variants) or
`CamelError::Config` (registration faults). An unsupported body variant SHALL
map to `CamelError::ProcessorError` for every schema type, and its message
SHALL name the accepted body variants; for the protobuf type the message
SHALL also name the stream conversion mechanism (`stream_cache`). For the
XSD schema type, document rejection SHALL stay `ProcessorError` while the
xml bridge reports document rejection and parser-setup faults under one
error kind; realignment of XSD document rejection to `ValidationError`
(400) SHALL NOT happen before the bridge separates the kinds. A missing
or uncompilable schema discovered at route build SHALL stay
`CamelError::EndpointCreationFailed`. The client-visible status SHALL follow
the variant through the shared transport mapping: a `ValidationError` from
this component answers HTTP 400 with the `validation_error` body code, and
a `ProcessorError` or `Config` answers the 5xx class (HTTP 500, body
`Internal Server Error`).

#### Scenario: validation error from the validator answers 400

- **GIVEN** a live HTTP route whose validator step is preceded by
  `stream_cache` so the request body is materialized
- **WHEN** a schema-rejected JSON body is posted
- **THEN** the shared transport mapping answers HTTP 400 with the
  `validation_error` body code and a message carrying the schema violation
  and `at /x`

#### Scenario: processor error from the validator answers 500

- **GIVEN** a live HTTP route whose validator has a `maxPayloadBytes` limit
  and is preceded by `stream_cache`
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

- **GIVEN** a JSON, YAML, or XSD validator and a body variant it cannot
  consume
- **WHEN** the exchange is validated
- **THEN** the failure stays `CamelError::ProcessorError`, because the
  component does not blame the client for a route-wiring fault

#### Scenario: protobuf unconverted stream body answers 500, not 400

- **GIVEN** a live HTTP route `http -> validator(protobuf)` without
  `stream_cache`, so the consumer delivers `Body::Stream`
- **WHEN** any request body is posted
- **THEN** the validator raises `CamelError::ProcessorError` whose message
  names the required conversion (`stream_cache`), and the shared transport
  mapping answers HTTP 500 with the fallback body `Internal Server Error`
  (plain text — the 500 arm emits no JSON error code) — never 400

#### Scenario: protobuf invalid payload answers 400

- **GIVEN** a live HTTP route whose protobuf validator step is preceded by
  `stream_cache`
- **WHEN** a body that violates the protobuf descriptor is posted
- **THEN** the validator raises `CamelError::ValidationError` and the shared
  transport mapping answers HTTP 400 with the `validation_error` body code

#### Scenario: XSD document rejection stays 5xx while the bridge conflates fault kinds

- **GIVEN** a compiled XSD schema whose bridge reports the document invalid
  under the shared `VALIDATION_FAILED` error kind (the same kind the bridge
  emits for parser/setup faults)
- **WHEN** the exchange is validated
- **THEN** the failure stays `CamelError::ProcessorError` and answers the 5xx
  class (HTTP 500), because projecting document rejection to
  `ValidationError` would also promote engine faults to 400; the mapping
  SHALL be realigned to `ValidationError` only after the bridge separates
  the fault kinds

#### Scenario: XSD engine fault answers 500

- **GIVEN** a compiled XSD schema whose bridge returns a transport fault
- **WHEN** the exchange is validated
- **THEN** the failure stays `CamelError::ProcessorError` and answers the 5xx
  class; an XSD registration failure stays `CamelError::Config`

#### Scenario: route-build schema fault stays an endpoint creation error

- **GIVEN** a schema file that is missing or cannot be compiled
- **WHEN** the endpoint is created
- **THEN** creation fails with `CamelError::EndpointCreationFailed`,
  unchanged
