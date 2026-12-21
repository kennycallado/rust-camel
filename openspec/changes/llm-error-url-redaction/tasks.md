# Tasks: llm-error-url-redaction

Single-phase change (design.md has no `## Phases` section). All work in one
crate, one file plus its test module.

## camel-component-llm

### Task 1.1: Redact the attached URL in transport-error Network text

**Files:**
- `crates/components/camel-component-llm/src/provider/http_errors.rs` (modified)

**Steps:**
1. Add a private pure formatter in `http_errors.rs`:
   `fn redacted_transport_text(display: &str, url: Option<&str>) -> String`
   (crate-internal, used by `map_reqwest_error` and unit tests):
   - `None` → return `display.to_string()` unchanged (reqwest appends no
     suffix when no URL is attached).
   - `Some(url_str)` → compute `suffix = format!(" for url ({url_str})")`;
     if `display.strip_suffix(&suffix)` succeeds, return
     `format!("{kind} for url ({})", redact_url(url_str))` where `kind` is
     the stripped prefix; otherwise (suffix mismatch) return
     `format!("request to {} failed", redact_url(url_str))` — never echo any
     part of `display`.
   - Import `camel_api::redact::redact_url` (crate already depends on
     camel-api; see `src/config.rs:160-161` precedent).
2. Change the `Network` arm of `map_reqwest_error` (line 64) from
   `LlmError::Network(err.to_string())` to
   `LlmError::Network(redacted_transport_text(&err.to_string(), err.url().map(|u| u.as_str())))`.
   Do NOT touch the timeout/connect arms, the `debug_assert`, or any other
   function in the file.
3. Add the four unit tests from the Tests block below inside the existing
   `mod tests` (reuse the existing `connect_error()` and `timeout_error()`
   async fixtures for real-error shapes; attach URLs with
   `reqwest::Error::with_url` — it takes `mut self`, so call it on the owned
   fixture error; strip with `Error::without_url` for the URL-less fixture).
4. Run `cargo fmt` and the Acceptance commands; fix anything they flag.

**Tests:** (executable spec — name, arrange, act, assert; command for all:
`cargo test -p camel-component-llm --features decisions http_errors` then the
full lane run `cargo test -p camel-component-llm --features decisions`.
NOTE: `http_errors` is feature-gated in `provider/mod.rs`
(`#[cfg(any(feature = "decisions", "openai", "ollama",
"generic-providers", "all-providers"))]`), so a plain `--lib` run compiles
ZERO of these tests while exiting 0 (rc-2co7z trap class) — the
`--features decisions` flag is mandatory for this module's tests.)

- `network_text_redacts_attached_url`:
  arrange — build an owned connect-refused error via the existing
  `connect_error()` fixture pattern, then attach
  `reqwest::Url::parse("http://user:secret@127.0.0.1:9/v1/models?markerkey=markervalue#markerfrag")`
  via `Error::with_url` (keep the URL literal as written — port 9 survives
  url-crate serialization and matches the assert; only the fixture's dial
  target is irrelevant); assert
  `raw_err.to_string().contains("user:secret") && .contains("markervalue") && .contains("markerfrag")`
  BEFORE mapping (vacuous-fixture guard) →
  act — `map_reqwest_error(&raw_err, crate::LlmHttpPolicy::chat(), None)` →
  assert — result matches `LlmError::Network(text)`; `text` is EXACTLY
  `error sending request for url (http://***@127.0.0.1:9/v1/models?[redacted]#[redacted])`
  (kind message preserved — this exact-equality assert kills a degenerate
  formatter that always emits the fail-closed fallback); consequently `text`
  does NOT contain `secret`, `user:secret`, `markerkey`, `markervalue`,
  `markerfrag`, and DOES contain `***@127.0.0.1:9` and
  `?[redacted]#[redacted]`.
  expected — fails before Step 1-2 (contains `user:secret`), passes after.
- `decision_deadline_timeout_ignores_url_text`:
  arrange — owned timeout error via the existing `timeout_error()` fixture
  with the same userinfo URL attached via `with_url` →
  act — `map_reqwest_error(&err, crate::LlmHttpPolicy::decision(),
  Some(Duration::from_secs(90)))` →
  assert — result matches `LlmError::Timeout(total)` with
  `total == Duration::from_secs(90)`; the mapped error's Display contains no
  URL text (no `user:secret`, no `127.0.0.1:9`).
  expected — passes before and after (classification unchanged); it pins the
  arm against regression.
- `network_text_suffix_mismatch_fails_closed`:
  arrange — none (pure function) →
  act — `redacted_transport_text("GET http://user:secret@h/p failed
  somehow", Some("http://user:secret@h/p"))` (display text contains the
  unredacted URL but NOT in reqwest's ` for url ({url})` suffix form) →
  assert — output is exactly
  `format!("request to {} failed", redact_url("http://user:secret@h/p"))`;
  contains no `user:secret` and no `somehow`.
  expected — fails before Step 1 (function absent), passes after.
- `network_text_without_url_passthrough`:
  arrange — owned connect-refused error via `connect_error()`, stripped via
  `.without_url()` →
  act — `map_reqwest_error(&err, crate::LlmHttpPolicy::chat(), None)` →
  assert — result matches `LlmError::Network(text)` with `text ==
  "error sending request"`; the full `LlmError` Display is
  `"network error: error sending request"` (both levels preserved — carry-in
  note from spec bless round 3).
  expected — passes before and after (passthrough unchanged); it pins the
  arm.

**Acceptance:**
- `cargo test -p camel-component-llm --lib` exit 0 (vacuous for the new
  tests — they are feature-gated out under default features; the
  `--features decisions` lane run below is the authoritative gate for them).
- `cargo test -p camel-component-llm --features decisions` exit 0 with
  388 + 4 = 392 passed (baseline 388; new tests: 4; record exact counts).
- `cargo clippy -p camel-component-llm --all-targets -- -D warnings` exit 0.
- `cargo fmt --check --all` exit 0.
- `openspec validate llm-error-url-redaction --type change` exit 0 (cwd: the
  worktree root).
- No new public API: `redacted_transport_text` stays private to the module
  (no `pub`), no signature change to `map_reqwest_error`.
- Timeout/connect arms byte-identical to the pre-change file (verify by
  reading the diff: only line 64's Network arm and the added formatter +
  tests changed).

- [x] 1.1
