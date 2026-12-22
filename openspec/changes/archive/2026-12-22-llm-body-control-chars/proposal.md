# Proposal: llm-body-control-chars

## Why

`truncate_body` in `camel-component-llm` (`src/provider/http_errors.rs`)
bounds provider error bodies to `MAX_BODY_ERROR_BYTES` (200) but keeps
control characters, so provider-supplied text in `AuthFailed`,
`InvalidRequest`, `QuotaExceeded` and `ProviderUnavailable` details can
carry raw newlines and other control characters into log lines and error
displays. `LlmError::protocol` (rc-3lnv3) already sanitizes control
characters for decision `Protocol` errors only. bd rc-0zk70 asks to extend
the same hygiene to body-derived error details and add tests.

## What Changes

- `truncate_body` replaces every control character (`char::is_control`)
  with `?` after truncation, matching the `LlmError::protocol` sanitizer.
  Classification input (`is_insufficient_quota`) stays raw — the quota
  check parses the original JSON body.
- The `_` status arm in `map_status` (unrecognized status →
  `LlmError::provider("HTTP {status}: {body}")`) sanitizes the body part
  via `truncate_body`.
- The genai `ChatResponse { body }` mapping (`src/provider/genai_adapter.rs`)
  routes through `LlmError::protocol(..)` so the echoed body is sanitized
  AND bounded (today it is neither).
- The genai webc `ResponseFailedNotJson { content_type, body }` and
  `ResponseFailedInvalidJson { body, cause }` variants (genai 0.6.5,
  embedding-path JSON parse failures) currently fall to
  `LlmError::Network(other.to_string())` with unbounded, unsanitized body
  text; they get explicit arms producing a bounded, sanitized `Network`
  detail (retryability unchanged).
- A shared crate-private helper `sanitize_control_chars` in `error.rs`
  replaces the inline sanitizer in `LlmError::protocol` (single source of
  truth; no public API change).

Affected crates: `camel-component-llm` only. Excluded: classification
semantics, public API surface, other crates, `docs/**`.

## Acceptance criteria

- Control characters (`\n`, `\r`, `\t`, `\0`, ESC, U+0085) in a response
  body are replaced with `?` in the emitted error detail for AuthFailed
  (401), InvalidRequest (400/413/415), QuotaExceeded (429
  insufficient_quota), ProviderUnavailable (5xx) and the fallback status
  arm; no raw newline survives.
- Multibyte bodies truncated at the 200-byte cap never panic and stay
  within the bound; a U+0085-before-the-cut fixture distinguishes the
  sanitize-after-truncation order.
- `is_insufficient_quota` classifies the raw body unchanged (JSON with
  newline/tab whitespace and the quota marker beyond byte 200 still
  classifies).
- Genai embedding-path JSON failures (`ResponseFailedNotJson`,
  `ResponseFailedInvalidJson`) produce bounded, sanitized `Network`
  details.
- Existing test counts (before/after, `--features decisions` and
  `--features decisions,openai`) stay green.

## Risk budget

Acceptable: display-text changes in error details (observable but
diagnostic-only), a refactor of the inline sanitizer in `error.rs` behind
the same behavior. Out of bounds: public API changes, classifier changes,
crates other than `camel-component-llm`, log/redaction infrastructure
outside this component.

## bd

rc-0zk70 (p3 task).
