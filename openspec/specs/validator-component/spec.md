# validator-component Specification

## Purpose

Define the normative contract for the `validator:` component's schema validation producers: the accepted schema types and URI options, route-build failure behavior, and per-exchange validation semantics for the protobuf schema type.
## Requirements
### Requirement: Protobuf schema type contract

The `validator:` component SHALL accept `schemaType=protobuf` (alias `type=protobuf`; both keys SHALL agree and unknown values SHALL be rejected) over a `.proto` path or a precompiled descriptor set (`.binpb`, `.pb`, `.desc`, `.protoset`). The `.proto` extension SHALL infer the protobuf schema type. The `message` query parameter (a fully-qualified message name) SHALL be REQUIRED; a missing or empty `message` SHALL fail endpoint creation with a config error naming `message`. The descriptor SHALL be compiled once at endpoint creation through the hermetic proto compiler (ADR-0084) with empty include paths and the existing schema-path traversal rejection. A missing proto file or a compile error SHALL fail route creation.

#### Scenario: protobuf URI parses with required message

- **GIVEN** `validator:schemas/person.proto?schemaType=protobuf&message=test.v1.Person` (the `type=protobuf` alias behaves identically)
- **WHEN** the endpoint is created
- **THEN** the descriptor compiles once and validation runs against `test.v1.Person`

#### Scenario: missing message fails at route build

- **GIVEN** a protobuf URI without `message` or with an empty value
- **WHEN** the endpoint is created
- **THEN** creation fails with a config error naming `message`

#### Scenario: compile error fails at route build

- **GIVEN** a proto file that fails to compile or a missing file
- **WHEN** the endpoint is created
- **THEN** creation fails with an error naming the schema path

### Requirement: Protobuf validation semantics

The protobuf validator SHALL accept `Body::Json` as the primary form plus `Body::Text` and `Body::Bytes` parsed as UTF-8 JSON. It SHALL reject unknown fields, wrong scalar, enum or oneof shapes, malformed JSON, and non-UTF-8 bytes with a validation error (`CamelError::ValidationError`), mapped by the shared transport mapping to HTTP 400. It SHALL reject unsupported body variants with an error naming the accepted variants. It SHALL NOT encode or decode protobuf and SHALL NOT mutate the body, which SHALL pass through byte-identical with no JSON normalization. JSON `null` and missing proto3 fields SHALL follow proto3 default semantics. The `maxPayloadBytes` option SHALL keep the unchanged payload-too-large path, and `headerName`, `failOnNullBody`, and `failOnNullHeader` SHALL apply unchanged.

#### Scenario: valid JSON body passes with the body unchanged

- **GIVEN** a valid person JSON body
- **WHEN** it is validated
- **THEN** the exchange passes and the body is byte-identical afterward

#### Scenario: unknown field rejected

- **GIVEN** a JSON body with a field absent from the descriptor
- **WHEN** it is validated
- **THEN** validation fails with a validation error (`CamelError::ValidationError`) that the shared transport mapping turns into HTTP 400

#### Scenario: wrong scalar type rejected

- **GIVEN** a JSON body with a wrong scalar type for a declared field
- **WHEN** it is validated
- **THEN** validation fails

#### Scenario: malformed JSON rejected

- **GIVEN** a `Body::Text` body that is not valid JSON
- **WHEN** it is validated
- **THEN** validation fails

#### Scenario: non-UTF-8 bytes rejected

- **GIVEN** a `Body::Bytes` body that is not valid UTF-8
- **WHEN** it is validated
- **THEN** validation fails

#### Scenario: null and missing fields follow proto3 defaults

- **GIVEN** an empty JSON object or a body with `null` fields
- **WHEN** it is validated
- **THEN** validation passes

#### Scenario: payload bound applies

- **GIVEN** `maxPayloadBytes` configured and an oversized body
- **WHEN** it is validated
- **THEN** the exchange is rejected with a payload-too-large error

#### Scenario: header validation path applies

- **GIVEN** `headerName` configured and a valid JSON header value present
- **WHEN** the exchange is validated
- **THEN** the header value is validated instead of the body

### Requirement: Protobuf descriptor hot reload

A validator endpoint with a protobuf schema SHALL register a reload target in
the `TemplateReloadRegistry` for its route when a route id is available (the
`validator-bridge` fallback id registers nothing), holding the compiled
descriptor behind an atomic swap cell and exposing the committed schema file
plus its resolved local imports as watch sources. On reload, the endpoint
SHALL recompile the `.proto` in-process within a fixed 5000 ms deadline
matching camel-template's `reload_timeout_ms` — with the synchronous
compilation isolated from the async runtime — and swap the descriptor
together with the recomputed source list atomically. A failed or timed-out
recompile SHALL keep the previously committed descriptor and leave the
endpoint serving, and no commit SHALL happen after the deadline passes.

#### Scenario: descriptor recompiles on reload

- **GIVEN** a running validator endpoint with a compiled protobuf descriptor
- **WHEN** the `.proto` source changes and the route's reload runs
- **THEN** the descriptor is recompiled and swapped, and the next validation
  uses the new schema

#### Scenario: import-only edit recompiles the descriptor

- **GIVEN** a running validator endpoint whose schema imports another local
  `.proto` file
- **WHEN** only the imported file changes and the route's reload runs
- **THEN** the recompiled descriptor reflects the import change after the
  swap

#### Scenario: reload that adds a local import reports the new source

- **GIVEN** a running validator endpoint with a committed source list
- **WHEN** a reload commits a schema that imports a new local `.proto` file
- **THEN** the new file appears in the target's watch sources afterwards

#### Scenario: failed recompile keeps prior descriptor

- **GIVEN** a running validator endpoint with a compiled protobuf descriptor
- **WHEN** the `.proto` source becomes invalid and the route's reload runs
- **THEN** the reload fails, the prior descriptor keeps validating, and the
  endpoint stays in service

#### Scenario: stalled build times out without commit

- **GIVEN** a validator reload whose compilation does not finish within the
  configured deadline
- **WHEN** the deadline passes
- **THEN** the reload is abandoned with an error and no descriptor swap
  happens afterwards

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

### Requirement: XSD schema-set discovery refusals

The XSD schema-set discovery layer (`schema_set.rs`) SHALL refuse, with an
endpoint-class error at endpoint creation (before any bridge call):

- any input to virtual-path normalization — the literal root basename, an
  alias value, or a resolved import/include target — that contains a
  backslash `\`, a question mark `?`, or a hash `#`, whether literal or
  produced by the single percent-decode applied to alias values and resolved
  targets; and
- any schema resource whose bytes declare a DOCTYPE.

Exact-match absolute alias URI keys are NOT subject to this refusal (they are
validated as absolute URIs and never normalized).

This policy is a deliberate fail-closed superset of the Java xml-bridge
reference: the bridge refuses raw `?`/`#` only in relative references and
`\` via `normalizeVirtual`, treating `?`/`#` as filename data in root names,
alias values, and decoded references, and it refuses DOCTYPE-bearing
resources only at first validate (`preparseForDoctype`). Rust refuses the
same inputs earlier (endpoint creation) and uniformly in every normalization
position, including decoded `?`/`#` the bridge would accept post-decode.

#### Scenario: separator-bearing root filename refused at endpoint creation

- **GIVEN** a schema root whose file name contains a backslash, `?`, or `#`
- **WHEN** the endpoint is created
- **THEN** endpoint creation fails with an endpoint-class refusal error and no
  bridge call is made

#### Scenario: separator-bearing import target refused at endpoint creation

- **GIVEN** a root schema importing `weird?.xsd` (or `a\b.xsd`, `c#d.xsd`)
  from a nested importer or as an alias value
- **WHEN** the endpoint is created
- **THEN** the discovery layer refuses the virtual path with an
  endpoint-class refusal error before any bridge call

#### Scenario: decoded-delimiter import target refused at endpoint creation

- **GIVEN** a root schema importing `nested/child%23v1.xsd` or
  `nested/child%3Fv1.xsd`, whose single percent-decode produces `#` / `?`
- **WHEN** the endpoint is created
- **THEN** the discovery layer refuses the decoded virtual path with an
  endpoint-class refusal error (the bridge would accept the decoded key;
  Rust refuses it fail-closed)

#### Scenario: DOCTYPE-bearing schema resource refused at endpoint creation

- **GIVEN** a schema resource whose XML declares a DOCTYPE
- **WHEN** the endpoint is created
- **THEN** the discovery layer refuses the resource with an endpoint-class
  refusal error before any bridge call

#### Scenario: otherwise-valid separator-free schema sets remain accepted

- **GIVEN** a schema set whose virtual paths are separator-free after the
  applicable percent-decode (literal root basename, decoded alias values,
  decoded resolved targets) and whose resources declare no DOCTYPE
- **WHEN** the endpoint is created
- **THEN** discovery succeeds and behavior is unchanged

