## ADDED Requirements

### Requirement: Base64 and hex data formats

The system SHALL provide built-in `base64` and `hex` data formats resolved by the built-in data-format factory, mirroring the established materializing-format shape. Each SHALL carry a typed config with `deny_unknown_fields` (a stray key fails closed with `invalid config for data format '<name>': …`), a `max_input_size` cap on `marshal` enforced by the shared marshal materialization, and a `max_decoded_size` cap on the decoded unmarshal output (defaults 64 MiB input, 1 GiB decoded — the established cap constants). `base64` `marshal` SHALL encode the body bytes to `Body::Text` using the standard alphabet with padding; `hex` `marshal` SHALL emit lowercase hex text. Both `unmarshal`s SHALL accept `Body::Text` and `Body::Bytes` and produce `Body::Bytes`; base64 SHALL reject non-standard-alphabet characters (including `-`/`_`) and bad padding, hex SHALL accept either case and SHALL reject odd length and non-hex characters. Every rejection SHALL be a typed `CamelError` whose message names the format and a SANITIZED reason (offset or length class) obtained by MAPPING the codec's error variants into the format's own diagnostic — engine `Display` text is never forwarded (both engines' displays can print offending characters) and the message never contains the payload text, never panics, never silently truncates. The `max_decoded_size` cap SHALL bound allocation, not only returned bytes: the decoded size SHALL be computed from the input length BEFORE any decode buffer is allocated (hex: `input/2` exactly, odd length rejected pre-decode; base64: canonical decoded length `L/4*3 − trailing padding chars` after rejecting non-multiple-of-4 lengths), so an oversized valid encoding is rejected before decoding. `Body::Stream` SHALL fail closed with a codec-named `TypeConversionFailed` (`Base64DataFormat::…` / `HexDataFormat::…`), keeping the shared helpers' generic stream text unchanged, and the stream SHALL never be consumed. Empty-body decision: `marshal` of `Body::Empty` yields empty text and `unmarshal` of an empty body yields empty `Body::Bytes` (these codecs have no header or framing, so an empty payload encodes and decodes to empty; this differs from the archive formats' `Body::Empty` rejection). Existing formats, their bounds, and their error text SHALL NOT change.

#### Scenario: base64 byte round trip over text

- **GIVEN** an exchange whose body is `Body::Text("café")` (five UTF-8 bytes, so the encoding carries padding)
- **WHEN** the body is marshaled as `base64` and then unmarshaled as `base64`
- **THEN** marshal yields `Body::Text` in the standard alphabet with padding, and the unmarshaled body bytes equal the original UTF-8 bytes

#### Scenario: base64 byte round trip over non-UTF-8 bytes

- **GIVEN** an exchange whose body is `Body::Bytes` containing `[0x00, 0x01, 0x02, 0xFF]`
- **WHEN** the body is marshaled as `base64` and then unmarshaled as `base64`
- **THEN** the unmarshaled body equals the original bytes exactly

#### Scenario: hex byte round trip

- **GIVEN** an exchange whose body is `Body::Bytes` containing arbitrary non-UTF-8 bytes
- **WHEN** the body is marshaled as `hex` and then unmarshaled as `hex`
- **THEN** marshal yields lowercase hex text and the unmarshaled body equals the original bytes

#### Scenario: invalid base64 input is a typed error

- **GIVEN** a body whose text contains `-` or `_` (url-safe alphabet), or a base64 string with incorrect padding or length
- **WHEN** it is unmarshaled as `base64`
- **THEN** unmarshal fails with a typed `CamelError` whose message names the base64 format and a sanitized reason (offset or length class), and the message does not contain the payload text, with no silent truncation

#### Scenario: invalid hex input is a typed error and uppercase is accepted

- **GIVEN** a body whose text has odd hex length or contains non-hex characters such as `zz`
- **WHEN** it is unmarshaled as `hex`
- **THEN** unmarshal fails with a typed `CamelError` whose message names the hex format and a sanitized reason (index or length class), and the message does not contain the payload text
- **GIVEN** a body of uppercase hex text (`ABCD`)
- **WHEN** it is unmarshaled as `hex`
- **THEN** unmarshal succeeds and yields the decoded bytes

#### Scenario: format config rejects unknown fields

- **GIVEN** the factory is called with a config containing an unknown key for `base64` or `hex`
- **WHEN** `builtin_data_format_with_config` resolves the format
- **THEN** it fails closed with `invalid config for data format '<name>': …`

#### Scenario: marshal input and decoded output caps are enforced

- **GIVEN** a `base64` or `hex` format configured with `max_input_size` below the body size
- **WHEN** `marshal` is called
- **THEN** it fails naming `max_input_size`
- **GIVEN** the same format configured with `max_decoded_size` equal to a valid encoding's exact decoded size
- **WHEN** `unmarshal` is called on that encoding (a padded base64 value at exactly the cap)
- **THEN** unmarshal succeeds
- **GIVEN** the cap one byte below the encoding's exact decoded size (canonical size computed from the input length)
- **WHEN** `unmarshal` is called
- **THEN** it fails naming `max_decoded_size` BEFORE any decode buffer is allocated — the rejection happens at the pre-decode bound, not after decoding

#### Scenario: stream bodies fail closed naming the codec

- **GIVEN** an exchange whose body is `Body::Stream`
- **WHEN** it is marshaled or unmarshaled by `base64` or `hex`
- **THEN** the operation fails with `CamelError::TypeConversionFailed` whose message names the codec (`Base64DataFormat` / `HexDataFormat`) and the stream is not consumed

#### Scenario: empty bodies round trip to empty

- **GIVEN** an exchange whose body is `Body::Empty`
- **WHEN** it is marshaled as `base64` or `hex`
- **THEN** the result is empty text
- **GIVEN** an empty `Body::Text` or empty `Body::Bytes`
- **WHEN** it is unmarshaled as `base64` or `hex`
- **THEN** the result is empty `Body::Bytes`

#### Scenario: registry resolution

- **GIVEN** a route requests `base64` or `hex`
- **WHEN** the built-in data-format factory resolves the name
- **THEN** it returns the corresponding data format implementation
