# proptest-redact-sse Specification

## Purpose
TBD - created by archiving change proptest-redact-sse. Update Purpose after archive.
## Requirements
### Requirement: Workspace proptest dev-dependency hygiene

The workspace SHALL declare `proptest = "1"` in root `Cargo.toml` `[workspace.dependencies]` and SHALL add `proptest = { workspace = true }` only to `[dev-dependencies]` of `camel-api` and `camel-component-http`. Neither crate SHALL depend on `proptest` in `[dependencies]`, and no other workspace crate SHALL add a `proptest` dependency in this change. Every `proptest!` block added by this change SHALL configure `FileFailurePersistence::Off` so test execution never creates `proptest-regressions/` files in the repository, and SHALL use explicit imports rather than glob imports so `lint-glob-imports` remains clean.

#### Scenario: Dev-dependency scoping and publishability gates stay clean

- **GIVEN** the updated root `Cargo.toml`, `crates/camel-api/Cargo.toml`, and `crates/components/camel-http/Cargo.toml`
- **WHEN** `cargo xtask lint-publish-cycles`, `cargo xtask lint-component-deps`, and `cargo xtask lint-glob-imports` execute
- **THEN** all three checks pass with zero violations
- **AND** `proptest` appears in zero `[dependencies]` tables across the workspace

#### Scenario: Proptest execution leaves no untracked persistence files

- **GIVEN** all `proptest!` blocks in `camel-api` and `camel-component-http` configured with `FileFailurePersistence::Off`
- **WHEN** `cargo test -p camel-api` and `cargo test -p camel-component-http` execute
- **THEN** all property tests pass
- **AND** zero `proptest-regressions/` directories or files exist in the working tree

### Requirement: Redactor panic-freedom and fragment-before-query safety

`redact_url_with_query_allowlist_impl` in `crates/camel-api/src/redact.rs` SHALL:

1. Compute its fragment-sentinel reservation with saturating subtraction (`cap.saturating_sub(11)`) so `cap < 11` never panics on underflow and the trailing `truncate_utf8_safe(&mut out, cap)` guarantees `out.len() <= cap` on a valid UTF-8 char boundary.
2. Strip `#` via `after_userinfo.split_once('#')` into `(before_fragment, has_fragment)` BEFORE running `split_once('?')` query redaction on `before_fragment`, then (when `has_fragment` is `true`) reserve `cap.saturating_sub(11)` and append `"#[redacted]"` before final truncation. A sensitive or credential-shaped query pair SHALL NEVER swallow `#` and expose `&`-delimited fragment bytes.

`authority_windows` SHALL skip any candidate window whose `start` is strictly less than the previous emitted window's `end`, ensuring strictly non-overlapping ascending windows so `mask_authority_windows` never panics or corrupts offsets when a scheme-prefixed backslash run occurs inside an open authority window (such as `"//ab:\\1234@"`, `"http://ab:\\user:password@host"`, or `"http://ab:\\@"`).

#### Scenario: Allowlist redactor handles cap values below 11 without underflow

- **GIVEN** an input URL containing `#` (such as `"tcp://host:61616?keepAlive=true#secret"`) and any `cap` in `0..11`
- **WHEN** `redact_url_with_query_allowlist_impl(input, keys, Some(cap))` executes
- **THEN** it completes without panicking
- **AND** the output is valid UTF-8 with byte length `<= cap` and contains zero bytes of the fragment payload

#### Scenario: Allowlist redactor strips ampersand-bearing fragments before query splitting

- **GIVEN** `"tcp://host?password=p#a=1&b=SECRET"` with `JMS_KEYS` and `"tcp://host?keep=1#u:p@h&b=SECRET"` with `&[]`
- **WHEN** `redact_url_with_query_allowlist` and `redact_url_with_query_allowlist_untruncated` execute
- **THEN** `"tcp://host?password=p#a=1&b=SECRET"` redacts to `"tcp://host?password=<redacted>#[redacted]"`
- **AND** `"tcp://host?keep=1#u:p@h&b=SECRET"` redacts to `"tcp://host?keep=1#[redacted]"`
- **AND** `"SECRET"` never appears in either output

#### Scenario: Nested scheme-prefixed backslash window masks without panicking or corrupting offsets

- **GIVEN** a raw URL containing a scheme-prefixed backslash run inside an open authority window (`"//ab:\\1234@"`, `"http://ab:\\user:password@host"`, `"http://ab:\\@"`)
- **WHEN** `redact_url`, `redact_url_fail_closed`, `redact_url_with_query_allowlist`, and `redact_url_with_query_allowlist_untruncated` execute
- **THEN** none of them panics
- **AND** `redact_url("http://ab:\\user:password@host")` equals `"http://***@host"` and `redact_url("http://ab:\\@")` equals `"http://***@"`
- **AND** `redact_url_fail_closed("http://ab:\\user:password@host")` equals `"[redacted]"`

### Requirement: URL redactor property invariants in camel-api

`crates/camel-api/src/redact.rs` SHALL include `proptest!` unit tests over arbitrary Unicode strings and structured adversarial URL inputs (mixing RFC 3986 schemes, `/` and `\` runs, `@`, `:`, `?`, `#`, `%40`/`%3A`/`%2F`, and multibyte UTF-8) verifying:

1. Panic-freedom, valid UTF-8, and exact byte-cap bounds: `<= 256` bytes for `redact_url`, `redact_url_fail_closed`, and `redact_url_with_query_allowlist`; `<= cap` bytes for `redact_url_with_query_allowlist_impl(..., Some(cap))` across `cap in 0usize..=300` (including `0..11`), with intact `#[redacted]` sentinel whenever `raw.contains('#')` and `cap >= 11`.
2. Idempotence of the four mathematically proven universally idempotent redactors: `mask_authority_windows`, `redact_url`, `redact_url_fail_closed`, and `redact_host`.
3. Authority-window and host masking invariants: for `out = mask_authority_windows(s)`, every window `(start, end)` in `authority_windows(&out)` carrying `@` has `&out[start..start + at] == "***"` at its last `@`; `window_has_at_sign(s)` implies `redact_url_fail_closed(s) == "[redacted]"` while `!window_has_at_sign(s)` implies `redact_url_fail_closed(s) == redact_url(s)`; `redact_host(s)` equals `format!("***@{after}")` when `s.rsplit_once('@')` is `Some((_, after))` and `s` otherwise.
4. Credential non-leakage on structured credential-bearing URLs: distinct secret tokens placed in qualifying authority userinfo (`//` windows, scheme-prefixed `\` windows with `>= 2`-char scheme or `>= 2` run length, or 1-char-scheme single-`\` windows carrying `user:secret@host` with `:` per `single_backslash_credential_gate`), strict-redactor queries/fragments, allowlist-redactor fragments (including `&`-bearing fragments after sensitive or credential-shaped query pairs), sensitive-key query values (literal or percent-encoded keys), and literal or `%40`/`%3A`/`%2F`-encoded credential-shaped query keys or values never appear in the redacted output.

#### Scenario: Arbitrary and adversarial URLs satisfy panic-freedom and byte-cap invariants

- **GIVEN** generated arbitrary Unicode strings and structured adversarial URL strings plus `cap` values across `0..=300`
- **WHEN** `redact_url`, `redact_url_fail_closed`, `redact_url_with_query_allowlist`, `redact_url_with_query_allowlist_untruncated`, `redact_url_with_query_allowlist_impl(..., Some(cap))`, and `redact_host` execute
- **THEN** every call returns without panicking
- **AND** `redact_url`, `redact_url_fail_closed`, and `redact_url_with_query_allowlist` outputs have byte length `<= 256`
- **AND** `redact_url_with_query_allowlist_impl(..., Some(cap))` outputs have byte length `<= cap` and end with `"#[redacted]"` whenever `raw.contains('#')` and `cap >= 11`

#### Scenario: Proven-idempotent redactors are fixed points on their own outputs

- **GIVEN** generated arbitrary Unicode and structured adversarial URL strings
- **WHEN** each of `mask_authority_windows`, `redact_url`, `redact_url_fail_closed`, and `redact_host` is applied twice
- **THEN** the second output equals the first output byte-for-byte

#### Scenario: Authority windows, fail-closed gating, and bare hosts obey exact masking invariants

- **GIVEN** generated arbitrary Unicode and structured adversarial URL strings
- **WHEN** `mask_authority_windows`, `redact_url_fail_closed`, `window_has_at_sign`, and `redact_host` execute
- **THEN** every authority window in `mask_authority_windows(s)` containing `@` has `"***"` as its entire prefix before the last `@`
- **AND** `redact_url_fail_closed(s)` equals `"[redacted]"` whenever `window_has_at_sign(s)` is `true` and equals `redact_url(s)` whenever `window_has_at_sign(s)` is `false`
- **AND** `redact_host(s)` equals `"***@{after}"` after the last `@` when `@` is present and equals `s` otherwise

#### Scenario: Structured credential-bearing URLs never echo secret tokens

- **GIVEN** structured URLs embedding distinct secret tokens in qualifying authority userinfo (`//`, `>= 2`-char scheme or `>= 2`-run `\`, or 1-char-scheme `\` with `:` before `@`), strict-redactor query parameters, sensitive-key query values (literal or percent-encoded keys), credential-shaped query keys or values (literal or `%40`/`%3A`/`%2F`-encoded), or fragments (including `&`-bearing fragments after sensitive or credential-shaped query pairs)
- **WHEN** `redact_url` and `redact_url_fail_closed` execute on all cases and `redact_url_with_query_allowlist` and `redact_url_with_query_allowlist_untruncated` execute with `JMS_KEYS` on all cases except benign query parameters
- **THEN** the redacted output does not contain any of the embedded secret tokens

### Requirement: SseFrameParser property invariants in camel-component-http

`crates/components/camel-http/src/sse_tests.rs` (the unit-test module of `crates/components/camel-http/src/sse.rs`) SHALL include `proptest!` unit tests exercising `SseFrameParser` verifying:

1. Chunk-split invariance: across arbitrary raw byte vectors and structured SSE streams (optional leading UTF-8 BOM, mixed `\n`/`\r`/`\r\n`, comments `:...`, `event:`, `id:`, `retry:`, multi-line `data:`, blank lines, and optional trailing unterminated lines) split at arbitrary chunk boundaries (including empty chunks and 1-byte chunks), incremental `push` + `finish` yields the exact same `Result<Vec<SseFrame>, String>` as single-shot `push` + `finish` and never panics.
2. Leading UTF-8 BOM chunk-split equivalence: for any non-BOM stream (`!bytes.starts_with(&[0xEF, 0xBB, 0xBF])`), prefixing `[0xEF, 0xBB, 0xBF]` and feeding across arbitrary chunk splits (including 1-byte splits across the 3 BOM bytes and interleaved empty chunks) yields the exact same `Result<Vec<SseFrame>, String>` as parsing the unprefixed stream.
3. Line-ending equivalence: for any structured sequence of CR/LF-free SSE lines (comments, fields, multi-line `data:` blocks, blank lines, and optional trailing unterminated line), rendering every line terminator uniformly as `\n`, uniformly as `\r\n`, or uniformly as `\r` yields identical `Result<Vec<SseFrame>, String>`.
4. Fail-closed `max_event_bytes` bound: any single-line, multi-line, or unterminated `data:` block composed of non-empty `data:` lines (or whose effective accumulated byte length after skipping leading empty `data:` lines, matching `sse.rs:196,273` `separator = if self.data.is_empty() { 0 } else { 1 }`, strictly exceeds `max_event_bytes`) returns `Err(CamelError::Io(OVERSIZE_EVENT_MESSAGE))` across arbitrary chunk splits without panicking or truncating into an emitted event and keeps `parser.data.len() <= max_event_bytes`; every `SseFrame::Event` emitted on arbitrary inputs satisfies `event.data.len() <= max_event_bytes`.

#### Scenario: Arbitrary chunking matches single-shot parsing on raw and structured streams

- **GIVEN** an arbitrary raw byte stream or a structured SSE stream and an arbitrary partition into chunks (including empty chunks and 1-byte chunks)
- **WHEN** the chunks are fed incrementally via `SseFrameParser::push` followed by `finish`
- **THEN** the resulting `Result<Vec<SseFrame>, String>` equals single-shot `push(&bytes)` followed by `finish` without panicking

#### Scenario: Chunked leading UTF-8 BOM matches unprefixed non-BOM stream

- **GIVEN** a non-BOM SSE stream (`!stream.starts_with(&[0xEF, 0xBB, 0xBF])`) prefixed with `[0xEF, 0xBB, 0xBF]` and split across arbitrary chunk boundaries including 1-byte splits within the BOM and empty chunks
- **WHEN** the prefixed chunks are parsed via `SseFrameParser`
- **THEN** the resulting `Result<Vec<SseFrame>, String>` equals parsing the unprefixed stream

#### Scenario: Uniform LF, CRLF, and CR renderings produce identical frames

- **GIVEN** a generated sequence of CR/LF-free SSE lines (events, multi-line data, comments, blank lines, and optional unterminated tail)
- **WHEN** the sequence is rendered with `\n`, with `\r\n`, and with `\r` and each rendering is parsed by `SseFrameParser`
- **THEN** all three renderings yield the exact same `Result<Vec<SseFrame>, String>`

#### Scenario: Oversize data payloads fail closed with OVERSIZE_EVENT_MESSAGE

- **GIVEN** a `max_event_bytes` bound in `1..=512` and a generated single-line, multi-line, or unterminated `data:` block of non-empty `data:` lines whose `\n`-joined byte length (or effective accumulated length after dropping leading empty `data:` lines) strictly exceeds `max_event_bytes`
- **WHEN** the bytes are fed to `SseFrameParser::new(max_event_bytes)` across arbitrary chunk splits
- **THEN** parsing returns `Err(CamelError::Io(message))` where `message == OVERSIZE_EVENT_MESSAGE`
- **AND** no truncated `SseFrame::Event` is emitted for that block and `parser.data.len() <= max_event_bytes`

