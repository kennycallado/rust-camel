# Design: llm-body-control-chars

## Probe / audit findings (mission evidence)

Read before designing: `src/provider/http_errors.rs` (all 423 lines),
`src/error.rs` (`LlmError::protocol` sanitizer), `src/decision/http.rs`
(decision error path), `src/provider/genai_adapter.rs` (chat error
mapping), canon `openspec/specs/llm-provider-adapter/spec.md`.

### Body-to-error-text paths (complete inventory)

| # | Site | Text produced | Bounded? | Sanitized today? |
|---|------|---------------|----------|------------------|
| 1 | `http_errors.rs` `truncate_body` (:12-19) | body, cap 200 at `floor_char_boundary`, suffix `...[truncated]` | yes | **no** |
| 2 | `http_errors.rs` `map_status` 401/403 → `AuthFailed { detail }` (:91-93) | `truncate_body(body)` | yes | **no** |
| 3 | `http_errors.rs` `map_status` 404 → `ModelNotFound` fallback (:94-98) | `truncate_body(body)` (only when model absent) | yes | **no** |
| 4 | `http_errors.rs` `map_status` 400/422 → `InvalidRequest` (:99) | `truncate_body(body)` | yes | **no** |
| 5 | `http_errors.rs` `map_status` 429 quota → `QuotaExceeded { detail }` (:100-102) | `truncate_body(body)` | yes | **no** |
| 6 | `http_errors.rs` `map_status` 5xx → `ProviderUnavailable` (:104-106) | `truncate_body(format!("HTTP {s}: {body}"))` | yes | **no** |
| 7 | `http_errors.rs` `map_status` `_` → `LlmError::provider` (:107) | `format!("HTTP {status}: {body}")` | yes (via `truncate_for_display`) | **no** |
| 8 | `decision/http.rs` 413/415 → `InvalidRequest` (:118) | `truncate_body(text)` (body after `redact_api_key`) | yes | **no** |
| 9 | `decision/openai.rs` (:185), `decision/system_one.rs` (:211) | `truncate_body(&e.to_string())` wrapped in `LlmError::protocol(..)` | yes | yes (outer `protocol()` sanitizes; content is a locally generated JSON parser diagnostic, not a provider body) |
| 10 | `genai_adapter.rs` `ChatResponse { body }` → `LlmError::Protocol` (:323-325) | `format!("chat response error: {body}")` | **no** | **no** |
| 11 | `genai_adapter.rs` `split_webc_error` → `ResponseFailedNotJson { content_type, body }` (:299-302 fall-through) | `other.to_string()` (genai 0.6.5 renders the body; emitted on the embedding path by the SDK's `src/webc/web_client.rs:116-131` in the genai-0.6.5 registry crate — NOT a repo path) | **no** | **no** |
| 12 | `genai_adapter.rs` `split_webc_error` → `ResponseFailedInvalidJson { body, cause }` (same fall-through) | `other.to_string()` (renders body + cause) | **no** | **no** |

Sites 1-6 and 8 map bodies through `truncate_body`; sites 7, 10, 11, 12
echo body text outside it. Mission 807's transport URL redaction
(`redacted_transport_text`, `map_reqwest_error` Network arm, canon
requirement "Transport error text redacts the attached request URL") is a
SEPARATE path — `map_reqwest_error` handles `reqwest::Error` values while
sites 1-8 and 10-12 handle response bodies (site 9 is a locally generated
JSON parser diagnostic, not a provider body); it neither feeds nor
consumes body mapping and stays untouched.

### Classifier isolation

`is_insufficient_quota(status, body)` (:112-125) parses the body as JSON
(`serde_json::from_str`) and matches `error.code` /
`error.type == "insufficient_quota"`. The `map_status` guard at :100
passes that input unchanged. "Raw" in this design means the input to
`map_status` BEFORE any display processing — on the decision path that is
still the 8 MiB `read_capped` output after `redact_api_key` (existing
behavior, preserved unchanged). Sanitization MUST stay display-only: the
guard continues to receive the raw body, so JSON-whitespace newlines
inside a quota body keep classifying even when the marker sits beyond
byte 200 (the display cut cannot affect classification). No input to
`is_insufficient_quota` is ever sanitized.

## Approach

1. **Shared sanitizer.** Extract the inline sanitizer from
   `LlmError::protocol` (`error.rs` :177-184) into a crate-private helper
   in `error.rs`:
   `pub(crate) fn sanitize_control_chars(text: &str) -> String` — maps
   every `char::is_control` to `'?'`. `LlmError::protocol` calls it; the
   behavior is byte-identical. Single source of truth, no public API.
2. **`truncate_body` = truncate, then sanitize.** After the existing
   byte-cap + `floor_char_boundary` + suffix logic, run the result
   through `sanitize_control_chars`. Sites 1-6, 8, 9 are covered by this
   one change; the truncation contract (`MAX_BODY_ERROR_BYTES` bound,
   `...[truncated]` suffix, UTF-8 boundary safety) is unchanged.
3. **Site 7 (`_` arm):** `LlmError::provider(format!("HTTP {status}: {}",
   truncate_body(body)))` — the body part gets the same display
   sanitizer; `provider()`'s own total cap stays as the outer bound.
4. **Site 10 (`ChatResponse`):** route through the existing constructor:
   `LlmError::protocol(format!("chat response error: {body}"))` — this
   adds BOTH the sanitize and the missing bound (protocol truncates at
   200) with zero new code; it is exactly the constructor's documented
   purpose ("text that may carry provider-supplied values").
5. **Sites 11-12 (`ResponseFailedNotJson` / `ResponseFailedInvalidJson`):**
   explicit arms in `split_webc_error` producing a bounded, sanitized
   `Network` detail, e.g. `LlmError::Network(truncate_body(&format!(...)))`
   rendering the content-type/body/cause through the same display
   sanitizer. The variant stays `Network` (retryability unchanged from
   today's fall-through).
6. **Tests** in `http_errors.rs` `mod tests` (+ genai-adapter tests for
   sites 10-12): control-char replacement per variant, multibyte boundary
   safety, classifier isolation, fallback-arm assertion, plus a
   before/after test-count record. Genai-adapter tests require the
   `openai` feature (`openai = ["dep:genai"]`), so verification runs both
   `--features decisions` (lane row) and `--features decisions,openai`.

### Sanitizer ordering decision (recorded per mission order)

**Sanitize AFTER truncation.** Rationale:

- Byte bound: `char::is_control` replacement with `'?'` never grows the
  text (ASCII controls are 1 byte → 1 byte; multibyte controls such as
  U+0085 NEL, 2 bytes in UTF-8, shrink). Output length is therefore
  ≤ 200 + suffix bytes when truncated, ≤ input length otherwise.
- The cut position stays the existing raw-byte
  `floor_char_boundary(MAX_BODY_ERROR_BYTES)` — truncation behavior is
  byte-identical to today for any input, so existing truncation guarantees
  and tests are untouched.
- Panic safety: the sanitize step maps whole `char`s of an owned `String`;
  it cannot split a UTF-8 boundary. The multibyte risk lives only in the
  cut, which `floor_char_boundary` already handles (test proves `é`
  straddling byte 200 does not panic).

`LlmError::protocol` itself sanitizes-then-truncates
(`truncate_for_display`); its order is unchanged in this mission — only
its inline map moves to the shared helper, behavior-identical. Note the
deliberate SPLIT of orders across the two display paths:

- Body sites through `truncate_body` (sites 1-8, 11-12): truncate, THEN
  sanitize. Output stays ≤ cap + suffix bytes.
- Site 10 via the `protocol()` constructor: sanitize, THEN cut
  (`protocol`'s existing built-in order, applied to the prefixed JSON
  render). Both orders are bounded and boundary-safe; each path keeps its
  current cut semantics.

The boundary fixture (U+0085 + 197 ASCII bytes + `éZ`, 202 bytes) makes
the two orders OBSERVABLY different: `floor_char_boundary(200)` lands
inside `é`, so sanitize-after emits `?` + the 197 ASCII bytes +
`...[truncated]` with no `é`, while sanitize-then-truncate would include
the `é`. Note `char::is_control` matches the Cc category (U+0000-U+001F,
U+007F-U+009F — including U+0085 NEL, 2 bytes in UTF-8); it does NOT match
Zl separators such as U+2028, so U+2028 is not part of this change's
proof.

## Affected crates

- `camel-component-llm`: `src/error.rs` (extract helper, refactor
  `protocol`), `src/provider/http_errors.rs` (sanitize in `truncate_body`,
  `_` arm of `map_status`, tests), `src/provider/genai_adapter.rs` (site
  10 constructor swap; explicit `Network` arms for
  `ResponseFailedNotJson`/`ResponseFailedInvalidJson`),
  `src/provider/genai_adapter_tests.rs` (tests for sites 10-12). No other
  crate.

## Architecture boundaries

Component-internal display hygiene. No `camel-api` port, no new public
API (`pub(crate)` helper), no cross-crate contract change; the hexagonal
boundary test is unaffected. The error taxonomy variants and their
retryability are unchanged — only the detail strings' content changes.
Mission 807's URL-redaction requirement keeps passing (its tests assert
URL contents, and none of its fixture texts contain control characters;
the Network arm does not route through `truncate_body`).

## Alternatives considered

- **Sanitize-then-truncate** (protocol-style order): also bounded and
  safe, but moves the cut position for inputs whose first 200 bytes
  contain multibyte controls, changing today's truncation behavior for no
  hygiene gain. Rejected per mission-order preference.
- **Sanitize inside `LlmError::provider` / `truncate_for_display`**: one
  choke point, but it would scrub operator-supplied internal messages
  (e.g. component code, ADR-referenced texts) beyond provider bodies —
  wider blast radius than the bd fix asks for. Rejected.
- **Sanitize the classifier input** (`is_insufficient_quota`): would
  break quota detection for bodies where controls were significant and
  contradicts the mission constraint. Rejected; classifier stays raw.
- **Leave site 10 unchanged** (out of `truncate_body`'s reach): it is a
  live provider-body echo path and the mission order explicitly scopes
  "any body-echoing path found". Accepted into scope with the
  constructor-swap fix.
