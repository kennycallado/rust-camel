# llm-provider-adapter Delta

## ADDED Requirements

### Requirement: Body-derived error details are control-character free

The component SHALL replace every control character (`char::is_control`)
with `?` in provider-body-derived error detail text before that text
becomes part of an `LlmError` display string. Body text that maps through
`truncate_body` (the `map_status` detail arms, the decision 413/415 arm,
and the webc JSON-failure details) SHALL be sanitized AFTER the existing
byte-cap truncation, so `MAX_BODY_ERROR_BYTES`, the `...[truncated]`
suffix, and the UTF-8 boundary-safe cut position are unchanged; output
length SHALL NOT exceed the pre-sanitization length. The fallback status
arm (`LlmError::provider("HTTP {status}: {body}")`) SHALL pass the body
part through `truncate_body` (bounded, sanitized) before the outer
`Provider` cap. The genai `ChatResponse { body }` protocol mapping SHALL
route through the `LlmError::protocol` constructor, which sanitizes the
prefixed body render BEFORE its own 200-byte cut. The webc
`ResponseFailedNotJson` and `ResponseFailedInvalidJson` variants SHALL
produce a bounded, sanitized `LlmError::Network` detail (retryability
unchanged from the current fall-through). Quota classification SHALL read
the raw body — defined as the input to `map_status` before any display
processing (the decision path's existing 8 MiB cap and API-key redaction
are preserved) — so control characters inside a JSON body SHALL NOT
change `is_insufficient_quota` classification. The reqwest transport path
(`map_reqwest_error`) is a separate branch and keeps the "Transport error
text redacts the attached request URL" requirement's existing behavior,
whose canonical regression tests remain authoritative.

#### Scenario: control characters in a 401 body are replaced

- **WHEN** a provider responds `401` with a body containing `\n`, `\r`,
  `\t`, `\0`, and ESC bytes inside visible text
- **THEN** the `AuthFailed` detail contains no control character (each
  replaced by `?`) and no raw newline survives

#### Scenario: 400 / 413 / 415 / 503 bodies are sanitized per variant

- **WHEN** error bodies containing control characters map through
  `map_status` (400 → `InvalidRequest`, 503 → `ProviderUnavailable`) or
  through the decision arm for each of 413 and 415 → `InvalidRequest`
- **THEN** each emitted detail string contains no control character

#### Scenario: fallback status arm sanitizes the body part

- **WHEN** a response carries a status with no dedicated arm (e.g. `418`)
  and its body contains control characters
- **THEN** the mapped `Provider` error text contains no control character
  and stays within the display cap

#### Scenario: multibyte body truncation pins the sanitize-after order

- **WHEN** `truncate_body` receives a 202-byte body consisting of U+0085
  (2 bytes), 197 ASCII bytes, then `é` and `Z` (cut boundary inside `é`)
- **THEN** the result is `?` followed by the 197 ASCII bytes followed by
  `...[truncated]`, contains no `é`, and does not panic

#### Scenario: quota classification reads the raw body

- **WHEN** a `429` body is newline/tab-formatted JSON whose
  `error.code == "insufficient_quota"` marker sits beyond byte 200 of the
  raw input to `map_status`
- **THEN** `is_insufficient_quota` returns `true` on that raw input and
  the mapped `QuotaExceeded` detail carries the sanitized, truncated
  (control-free) form

#### Scenario: chat-response body echo is bounded and sanitized

- **WHEN** a genai `ChatResponse { body }` error carries a JSON string
  document consisting of a literal raw U+0085, 175 `a` bytes, then `é`
  and `Z` (the prefixed render exceeds 200 bytes both raw and
  sanitized; raw U+0085 is valid inside a JSON string, while ASCII
  newlines would be escaped)
- **THEN** the mapped `Protocol` error text contains no control
  character, retains the `chat response error: ` prefix, `?`, the 175
  `a` bytes and the `é` (proving sanitization happens BEFORE the cut),
  drops the `Z`, and ends with `...[truncated]`

#### Scenario: webc JSON-failure variants produce bounded sanitized Network details

- **WHEN** the embedding path fails with genai webc
  `ResponseFailedNotJson { content_type, body }` or
  `ResponseFailedInvalidJson { body, cause }` where the body contains
  control characters and exceeds the display cap
- **THEN** each maps to `LlmError::Network` whose text is control-free
  and bounded, and neither maps to a different taxonomy variant
