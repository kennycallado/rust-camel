## ADDED Requirements

### Requirement: convert_body_to empty-body totality

The body converter `camel_api::body_converter::convert` SHALL convert an
empty body (`Body::Empty`) to `Text` yielding an empty string and to `Bytes`
yielding empty bytes (total conversions: an empty payload is a value), and
SHALL keep the conversion of an empty body to `Json` or `Xml` strict (a
`TypeConversionFailed` error: an empty JSON/XML document is not a valid
document). The rule applies uniformly across every path that reaches the
converter: the DSL `convert_body_to` step and the `RouteBuilder`
`convert_body_to` method (both via `ConvertBodyTo`), `Body::try_into_text` /
`Body::try_into_bytes_body`, and pipeline body coercion
(`BodyCoercingProcessor` / `BodyCoercingSegment` under a `Text`/`Bytes`
body contract). All other source/target pairs in the converter SHALL keep
their existing behaviour.

#### Scenario: empty body converts to empty text

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: text`
- **THEN** the step completes successfully and the next step observes the
  input body as `Body::Text("")`

#### Scenario: empty body converts to empty bytes

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: bytes`
- **THEN** the step completes successfully and the next step observes the
  input body as empty `Body::Bytes`

#### Scenario: empty body to JSON stays strict

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: json`
- **THEN** the step fails with a `TypeConversionFailed` error mentioning the
  empty-to-Json conversion

#### Scenario: empty body to XML stays strict

- **GIVEN** an exchange whose input body is `Body::Empty`
- **WHEN** a route executes `- convert_body_to: xml`
- **THEN** the step fails with a `TypeConversionFailed` error mentioning the
  empty-to-Xml conversion

#### Scenario: empty payload over convert_body_to text completes end to end

- **GIVEN** a compiled YAML route containing `- convert_body_to: text`
  executed on an exchange whose input body is `Body::Empty` (as produced by
  an HTTP producer receiving a 204 response with no body, or by a filtered
  flow that leaves no body)
- **WHEN** the route runs
- **THEN** the route completes without a `TypeConversionFailed` error and
  the downstream step receives `Body::Text("")`
