# Tasks: llm-body-control-chars

## camel-component-llm

### Task 1.1: Shared control-char sanitizer, truncate_body hygiene, fallback arm

**Files:**
- `crates/components/camel-component-llm/src/error.rs` (modified)
- `crates/components/camel-component-llm/src/provider/http_errors.rs` (modified)

**Steps:**
1. In `error.rs`, add a crate-private helper next to `truncate_for_display`:
   `pub(crate) fn sanitize_control_chars(text: &str) -> String` that maps
   every `char` with `c.is_control()` to `'?'` (the exact map currently
   inlined in `LlmError::protocol`).
2. Refactor `LlmError::protocol` to call `sanitize_control_chars(&msg.into())`
   and keep the existing `truncate_for_display(&cleaned)` call — behavior
   must be byte-identical.
3. In `http_errors.rs`, extend the `use crate::error::{...}` import with
   `sanitize_control_chars` and change `truncate_body` to sanitize AFTER
   truncation: keep the existing `body.len()` check,
   `floor_char_boundary(MAX_BODY_ERROR_BYTES)` cut and `...[truncated]`
   suffix logic untouched, then return
   `sanitize_control_chars(&truncated_or_full)`. Update the doc comment to
   state control characters become `?` after the cut and that output length
   never exceeds the pre-sanitization length.
4. In `map_status`, change the catch-all arm to
   `_ => LlmError::provider(format!("HTTP {status}: {}", truncate_body(body)))`
   so the fallback body part is bounded and sanitized (the outer
   `provider()` cap is unchanged).

**Tests:** (executable spec — name, arrange, act, assert)
- `truncate_body_replaces_control_chars_short_body`: body
  `"line1\nline2\r\tX\0Y\u{1b}Z"` (ASCII, under 200 bytes) →
  `truncate_body(body)` → contains NO `\n`, `\r`, `\t`, `\0`, `\u{1b}`;
  contains `?` at each replaced position; the expected sanitized output
  (`line1?line2??X?Y?Z`) is preserved exactly.
- `truncate_body_replaces_control_chars_long_body`: a 300-byte body of
  `a` bytes with a `\n` every 10 bytes → `truncate_body(body)` → contains
  no control character, ends with `...[truncated]`, byte length ≤
  200 + `...[truncated]`.len().
- `truncate_body_multibyte_boundary_pins_sanitize_after_order`: body =
  `"\u{85}"` + `"a".repeat(197)` + `"éZ"` (202 bytes; cut boundary lands
  inside `é` at 199) → `truncate_body(body)` → returns without panicking,
  equals `"?" + "a".repeat(197) + "...[truncated]"`, contains no `é` and
  no `Z`.
- `map_status_fallback_arm_sanitizes_body`: two cases.
  (a) `map_status(418, "boom\nbang", None, None)` → matches
  `LlmError::Provider(text)` with `text` equal to
  `"HTTP 418: boom?bang"` (contains no `\n`).
  (b) `map_status(418, &"x\n".repeat(150), None, None)` (300 bytes) →
  matches `LlmError::Provider(text)` → `text` contains no control
  character and `text.len() <= 200 + "...[truncated]".len()`.
- `protocol_sanitizer_behavior_unchanged`: `LlmError::protocol("a\nb\u{7f}c")
  .to_string()` contains `a?b?c` and no control character (guards the
  refactor of step 2).

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target cargo test -p camel-component-llm --features decisions --lib` exits 0
- `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target cargo clippy -p camel-component-llm --features decisions --all-targets -- -D warnings` exits 0 (the flag is REQUIRED: `provider::http_errors` and `decision::http` are feature-gated and would never compile without it)
- `cargo fmt --check --all` exits 0

- [x] 1.1

### Task 1.2: Variant sweep, decision 413/415 arm, classifier isolation tests

**Files:**
- `crates/components/camel-component-llm/src/provider/http_errors.rs` (modified — `mod tests` only)
- `crates/components/camel-component-llm/src/decision/http.rs` (modified — `mod tests` only)

**Steps:**
1. In `http_errors.rs` `mod tests`, add the variant-sweep test below
   (direct `map_status` calls; no HTTP fixture needed for these arms).
2. In `decision/http.rs` `mod tests`, add a sibling test next to the
   existing `status_413_and_415_are_invalid_request` (reuse its wiremock
   `MockServer`/`Mock`/`DecisionHttp::new` pattern verbatim) — do NOT
   modify the existing test.
3. In `http_errors.rs` `mod tests`, add the classifier-isolation test
   below (raw JSON body, quota marker beyond byte 200).

**Tests:** (executable spec — name, arrange, act, assert)
- `map_status_control_chars_sanitized_per_variant`: body =
  `"auth failed\r\nsecond\tline\0esc\u{1b}end"`; for the rows
  `(401 → matches LlmError::AuthFailed { detail })`,
  `(400 → matches LlmError::InvalidRequest(text))`,
  `(404 with model = None → matches LlmError::ModelNotFound(text))`,
  `(503 → matches LlmError::ProviderUnavailable(text))` call
  `map_status(status, body, None, None)`, extract the detail/text string
  by pattern match → each string contains no `\n`, `\r`, `\t`, `\0`,
  `\u{1b}`; each contains `?`; the 503 text starts with `"HTTP 503: "`.
- `status_413_415_control_chars_sanitized_in_detail`: for `status` in
  `[413u16, 415]`, wiremock server (pattern of
  `status_413_and_415_are_invalid_request`: `MockServer::start`,
  `Mock::given(method("POST")).and(path("/x"))`,
  `ResponseTemplate::new(status).set_body_string("payload too big\nwith\ttab")`,
  `DecisionHttp::new(server.uri(), BaseUrlSource::Configured, "/x",
  Some("k".into()), SsrfPolicy::AllowInternal, Duration::from_secs(5))`)
  → `post_json(b"{}".to_vec(), "m")` errors with
  `LlmError::InvalidRequest(text)` → `text` contains no `\n` and no `\t`,
  contains `?`.
- `is_insufficient_quota_reads_raw_body_beyond_display_cut`: build a
  newline/tab-formatted JSON string with `\n`/`\t` placed BETWEEN JSON
  tokens only (never inside a string value — a raw `\n` inside a JSON
  string value makes `serde_json::from_str` fail) whose
  `error.code == "insufficient_quota"` marker sits
  beyond byte 200 of the final string (e.g. pad with a long filler field
  before `error`), total length > 200 bytes → assert
  `is_insufficient_quota(429, &raw)` is `true`; then
  `map_status(429, &raw, None, None)` matches
  `LlmError::QuotaExceeded { detail }` → `detail` contains no control
  character, ends with `...[truncated]`, and does NOT contain
  `insufficient_quota` (the marker is beyond the display cut, proving
  classification read the raw body while the detail shows the truncated
  sanitized form).

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target cargo test -p camel-component-llm --features decisions` exits 0 (all suites, counts recorded)
- `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target cargo clippy -p camel-component-llm --features decisions --all-targets -- -D warnings` exits 0
- `cargo fmt --check --all` exits 0

- [x] 1.2

### Task 1.3: Genai adapter body paths — ChatResponse and webc JSON failures

**Files:**
- `crates/components/camel-component-llm/src/provider/genai_adapter.rs` (modified)
- `crates/components/camel-component-llm/src/provider/genai_adapter_tests.rs` (modified)

**Steps:**
1. In `map_genai_error` (genai_adapter.rs ~:323), change the
   `genai::Error::ChatResponse { body, .. }` arm to
   `LlmError::protocol(format!("chat response error: {body}"))` (the
   constructor sanitizes then truncates at 200 bytes; today the arm uses
   `LlmError::Protocol` directly with neither bound nor sanitization).
2. In `split_webc_error` (genai_adapter.rs ~:299), add two explicit arms
   before the `other` fall-through, keeping the return type
   `Some(LlmError::Network(...))`:
   - `genai::webc::Error::ResponseFailedNotJson { content_type, body }` →
     `LlmError::Network(truncate_body(&format!("response content type
     '{content_type}' is not json: {body}")))`
   - `genai::webc::Error::ResponseFailedInvalidJson { body, cause }` →
     `LlmError::Network(truncate_body(&format!("response was invalid json
     ({cause}): {body}")))`
   Import `truncate_body` from `crate::provider::http_errors` (same
   module path the file already uses for `map_status`/`map_reqwest_error`).
3. In `genai_adapter_tests.rs`, add the two tests below (the file already
   has `use super::*;` so `map_genai_error`/`split_webc_error` and the
   imported `genai` items are in scope; `truncate_body` needs
   `use crate::provider::http_errors::truncate_body;`).

**Tests:** (executable spec — name, arrange, act, assert)
- `chat_response_body_sanitized_and_bounded`: body value =
  `serde_json::Value::String("\u{85}".to_owned() + &"a".repeat(175) +
  "éZ")`; error = `genai::Error::ChatResponse { model_iden:
  genai::ModelIden::new(genai::adapter::AdapterKind::OpenAI, "m"), body }`
  → `map_genai_error(&error, crate::LlmHttpPolicy::chat())` → matches
  `LlmError::Protocol(text)` → `text` starts with `"chat response error: "`,
  contains `?` followed by the 175 `a` bytes and `é`, does NOT contain
  `Z`, ends with `...[truncated]`, and contains no control character
  (retaining `é` while dropping `Z` proves sanitization happens BEFORE
  the cut, per the blessed delta scenario).
- `webc_json_failures_bounded_sanitized_network`: for the two fixtures
  `genai::webc::Error::ResponseFailedNotJson { content_type:
  "application/json".into(), body: "bad\nbody\u{85}".repeat(30) }` and
  `genai::webc::Error::ResponseFailedInvalidJson { body:
  "broken\rjson\u{7f}".repeat(30), cause: "expected value".into() }` →
  wrap each in `genai::Error::WebModelCall { model_iden:
  genai::ModelIden::new(AdapterKind::OpenAI, "m"), webc_error }` →
  `map_genai_error(&error, crate::LlmHttpPolicy::chat())` → each matches
  `LlmError::Network(text)` → `text` contains no `\n`, `\r`, `\u{85}`,
  `\u{7f}`; `text.len() <= 200 + "...[truncated]".len()`;
  `crate::error::is_retryable(&mapped)` is `true` for both (Network
  retryability preserved).

**Acceptance:**
- `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target cargo test -p camel-component-llm --features decisions,openai` exits 0 (all suites)
- `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target cargo clippy -p camel-component-llm --features decisions,openai --all-targets -- -D warnings` exits 0
- `cargo fmt --check --all` exits 0

- [x] 1.3

### Task 1.4: Verification evidence — counts and local suites

**Files:**
- none (verification only; no file changes)

**Steps:**
1. Baselines (captured BEFORE any code edit, at pristine HEAD by the
   conductor; files already exist):
   - `/home/shared/tmp/llm-body-control-chars/baseline-count.txt`:
     `--features decisions` → **392 passed / 0 failed / 14 ignored**
   - `/home/shared/tmp/llm-body-control-chars/baseline-list-decisions.txt`:
     406 test names (`cargo test -p camel-component-llm --features
     decisions -- --list`, sorted; includes the 14 ignored)
   - `/home/shared/tmp/llm-body-control-chars/baseline-list-decisions-openai.txt`:
     480 test names (`--features decisions,openai`; 466 passed + 14
     ignored at HEAD, measured by the plan-bless probe)
2. Run `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target
   cargo test -p camel-component-llm --features decisions` and record the
   aggregate pass/fail/ignored counts.
3. Capture the after name lists for both feature sets with the same
   `-- --list | grep ": test" | sort` pipeline into
   `/home/shared/tmp/llm-body-control-chars/after-list-decisions.txt` and
   `after-list-decisions-openai.txt`, then `diff` each against its
   baseline list: the diff must show ONLY additions (no removals, no
   renames).
4. Run `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target
   cargo test -p camel-component-llm --features decisions,openai` and
   record the same counts.
5. Run `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target
   cargo test -p camel-component-llm --lib` and confirm exit 0.
6. Run `CARGO_TARGET_DIR=/home/shared/tmp/llm-body-control-chars/target
   cargo build -p camel-component-llm` and confirm exit 0.

**Tests:** (executable spec — no new tests; verification commands)
- Counts comparison: expected after counts are exactly **400 passed /
  0 failed / 14 ignored** under `--features decisions` (392 baseline +
  8 new from Tasks 1.1-1.2; Task 1.3's two genai tests do NOT compile
  under `decisions` alone — their module gate requires `openai`) and
  **476 passed / 0 failed / 14 ignored** under `--features
  decisions,openai` (466 baseline + 10 new). Record both in the task
  report.
- Name-list diff: baseline vs after lists differ only by the new test
  names (`>` lines only in unified diff output).

**Acceptance:**
- Both feature-set test runs exit 0 with 0 failures
- Reported counts include the exact passed/failed/ignored numbers for
  `--features decisions` and `--features decisions,openai`
- No baseline test regressed (before/after names diff shows only additions)

- [x] 1.4
