# Tasks: sse-chunked-bom

## camel-component-http

### Task 1.1: Replace `first_chunk` with `BomState` in `SseFrameParser` and add chunked BOM unit tests

Covers `Requirement: Stream charset handling` in `openspec/changes/sse-chunked-bom/specs/sse-consumer/spec.md` (all 5 new scenarios plus the 3 preserved scenarios: `One BOM stripped at start`, `BOM mid-stream not stripped`, and `Mixed line endings`).

**Files:**
- `crates/components/camel-http/src/sse.rs` (modified)
- `crates/components/camel-http/src/sse_tests.rs` (modified)

**Steps:**
1. In `crates/components/camel-http/src/sse.rs`, define a private 4-variant enum `BomState` directly above `SseFrameParser`:
   `#[derive(Debug, Clone, Copy, PartialEq, Eq)] enum BomState { Start, SawEf, SawEfBb, Done }`.
2. In `SseFrameParser` (`crates/components/camel-http/src/sse.rs`), replace `first_chunk: bool` with `bom_state: BomState`, and initialize `bom_state: BomState::Start` in `SseFrameParser::new`.
3. In `SseFrameParser` (`crates/components/camel-http/src/sse.rs`), extract the existing per-byte framing body of `push` (`cr_pending` handling, `\r` and `\n` line dispatch via `self.take_line(frames)?`, `self.line_buf.push(byte)`, and `self.check_line_bound()?`) into a private method `fn feed_byte(&mut self, byte: u8, frames: &mut Vec<SseFrame>) -> Result<(), CamelError>`.
4. Rewrite `SseFrameParser::push(&mut self, chunk: &[u8]) -> Result<Vec<SseFrame>, CamelError>` to iterate `for &byte in chunk` (leaving `self.bom_state` unchanged on empty chunks `&[]`) and dispatch on `self.bom_state`:
   - `BomState::Done` -> `self.feed_byte(byte, &mut frames)?;`
   - `BomState::Start` -> if `byte == 0xEF`, set `self.bom_state = BomState::SawEf`; otherwise set `self.bom_state = BomState::Done` and call `self.feed_byte(byte, &mut frames)?;`
   - `BomState::SawEf` -> if `byte == 0xBB`, set `self.bom_state = BomState::SawEfBb`; otherwise set `self.bom_state = BomState::Done`, call `self.feed_byte(0xEF, &mut frames)?;`, and call `self.feed_byte(byte, &mut frames)?;`
   - `BomState::SawEfBb` -> if `byte == 0xBF`, set `self.bom_state = BomState::Done`; otherwise set `self.bom_state = BomState::Done`, call `self.feed_byte(0xEF, &mut frames)?;`, call `self.feed_byte(0xBB, &mut frames)?;`, and call `self.feed_byte(byte, &mut frames)?;`
5. In `SseFrameParser::finish(&mut self)` (`crates/components/camel-http/src/sse.rs`), set `self.bom_state = BomState::Done;` alongside clearing `line_buf`, `data`, `event`, `id`, `id_over_cap`, `retry_ms`, and `cr_pending`, returning `Ok(Vec::new())`.
6. In `crates/components/camel-http/src/sse_tests.rs`, add the 7 `#[test]` functions listed in **Tests** directly after `sse_parser_bom_stripped_only_at_stream_start`, using `.expect("reason")` (zero `.unwrap()` calls).

**Tests:**
- Test 1 (`Chunked BOM stripped across arbitrary boundaries`, `One BOM stripped at start`, `Mixed line endings`):
  - `name`: `sse_parser_bom_stripped_across_empty_and_split_chunks`
  - `setup`: Construct single-chunk baselines with `SseFrameParser::new(1024)` for five streams:
    (a) `b"\xEF\xBB\xBFdata: hello\n\n"` -> `[SseFrame::Event]` with `data == "hello"`,
    (b) `b"\xEF\xBB\xBF:ping\n"` -> `[SseFrame::Comment]`,
    (c) `b"\xEF\xBB\xBF\r\ndata: ok\n\n"` -> `[SseFrame::Event]` with `data == "ok"`,
    (d) `b"\xEF\xBB\xBF\ndata: lf\n\n"` -> `[SseFrame::Event]` with `data == "lf"`,
    (e) `b"\xEF\xBB\xBF\rdata: cr\n\n"` -> `[SseFrame::Event]` with `data == "cr"`.
  - `action`: Feed fresh `SseFrameParser::new(1024)` instances with:
    stream (a) split as `[b"", b"\xEF\xBB\xBFdata: hello\n\n"]`, `[b"", b"", b"\xEF\xBB\xBFdata: hello\n\n"]`, `[b"\xEF", b"\xBB\xBFdata: hello\n\n"]`, `[b"\xEF\xBB", b"\xBFdata: hello\n\n"]`, and `[b"", b"\xEF", b"", b"\xBB", b"", b"\xBF", b"data: hello\n\n"]`;
    stream (b) split as `[b"\xEF", b"\xBB\xBF:ping\n"]` and `[b"\xEF", b"\xBB", b"\xBF", b":ping\n"]`;
    stream (c) split as `[b"\xEF\xBB", b"\xBF\r", b"\ndata: ok\n\n"]` and byte-by-byte;
    stream (d) split as `[b"\xEF", b"\xBB\xBF\n", b"data: lf\n\n"]`;
    stream (e) split as `[b"\xEF\xBB", b"\xBF\r", b"data: cr\n\n"]` and `[b"\xEF", b"\xBB", b"\xBF", b"\r", b"data: cr\n\n"]`.
    Call `finish()` on each parser after pushing all chunks.
  - `assert`: Every chunked schedule yields the exact `Vec<SseFrame>` produced by its single-chunk baseline, every partial-BOM push returns an empty `Vec`, and every `finish()` returns `Ok(vec![])`.
  - `command`: `cargo test -p camel-component-http --lib sse_parser_bom_stripped_across_empty_and_split_chunks`
  - `expected`: FAIL before fix (current `push` clears `first_chunk` on `&[]`, `[0xEF]`, and `[0xEF, 0xBB]`, leaking BOM bytes so leading `data:` and `:ping` lines are dropped); PASS after fix.

- Test 2 (`Second BOM immediately after leading BOM not stripped`, `BOM mid-stream not stripped`):
  - `name`: `sse_parser_consecutive_bom_strips_only_first`
  - `setup`: Define three streams:
    (a) `b"\xEF\xBB\xBFdata: first\n\n\xEF\xBB\xBFdata: second\n\n"` (single-chunk baseline: 1 event with `data == "first"`; second event's `"\u{FEFF}data"` field is unknown and dropped),
    (b) `b"\xEF\xBB\xBF\xEF\xBB\xBFdata: dropped\n\ndata: \xEF\xBB\xBFkept\n\n"` (single-chunk baseline: 1 event with `data == "\u{FEFF}kept"`),
    (c) `b"\xEF\xBB\xBF\xEF\xBB\xBF:not-a-comment\n"` (single-chunk baseline: `vec![]`).
  - `action`: Feed fresh `SseFrameParser::new(1024)` instances with:
    stream (a) split as `[b"\xEF", b"\xBB\xBFdata: first\n\n\xEF\xBB\xBFdata: second\n\n"]`;
    stream (b) split as `[b"\xEF", b"\xBB\xBF", b"\xEF\xBB\xBFdata: dropped\n\ndata: \xEF\xBB\xBFkept\n\n"]`, `[b"", b"\xEF\xBB", b"\xBF\xEF", b"\xBB\xBFdata: dropped\n\ndata: \xEF\xBB\xBFkept\n\n"]`, and byte-by-byte;
    stream (c) split as `[b"\xEF\xBB", b"\xBF\xEF\xBB\xBF:not-a-comment\n"]`.
    Also create a parser, push `[b"\xEF", b"\xBB", b"\xBF", b"\xEF", b"\xBB", b"\xBF"]` byte-by-byte, and inspect `parser.line_buf`.
  - `assert`: Every chunked schedule matches its single-chunk baseline (`[Event(data: "first")]`, `[Event(data: "\u{FEFF}kept")]`, and `vec![]`), and the byte-by-byte double-BOM parser has `parser.line_buf == b"\xEF\xBB\xBF"` (proving the first BOM was stripped and the second BOM was retained verbatim).
  - `command`: `cargo test -p camel-component-http --lib sse_parser_consecutive_bom_strips_only_first`
  - `expected`: FAIL before fix (stream (a) drops `"first"` and double-BOM `line_buf` holds 6 bytes instead of 3); PASS after fix.

- Test 3 (`Partial non-BOM prefix preserved verbatim`):
  - `name`: `sse_parser_partial_non_bom_prefixes_match_single_chunk`
  - `setup`: Define four divergent-prefix streams and their single-chunk baselines using `SseFrameParser::new(1024)`:
    (a) `b"\xEF\x00\ndata: after-ef-nul\n\n"` -> `[Event(data: "after-ef-nul")]`,
    (b) `b"\xEF\xBB\x00\ndata: after-efbb-nul\n\n"` -> `[Event(data: "after-efbb-nul")]`,
    (c) `b"\xEF\r\ndata: after-ef-crlf\n\n"` -> `[Event(data: "after-ef-crlf")]`,
    (d) `b"\xEF\xEF\xBB\xBFdata: not-stripped\n\ndata: ok\n\n"` -> `[Event(data: "ok")]`.
  - `action`: Feed fresh `SseFrameParser::new(1024)` instances with:
    stream (a) split as `[b"\xEF", b"\x00\ndata: after-ef-nul\n\n"]`;
    stream (b) split as `[b"\xEF\xBB", b"\x00\ndata: after-efbb-nul\n\n"]` and `[b"\xEF", b"\xBB", b"\x00\ndata: after-efbb-nul\n\n"]`;
    stream (c) split as `[b"\xEF", b"\r", b"\ndata: after-ef-crlf\n\n"]` and `[b"\xEF", b"\r\n", b"data: after-ef-crlf\n\n"]`;
    stream (d) split as `[b"\xEF", b"\xEF\xBB\xBFdata: not-stripped\n\ndata: ok\n\n"]` and byte-by-byte.
    Also push `[b"\xEF", b"\xBB", b"\xBE"]` into one parser and `[b"\xEF", b"\xEF", b"\xBB", b"\xBF"]` into another parser and inspect `parser.line_buf`.
  - `assert`: Every chunked schedule matches its single-chunk baseline identically, the first unterminated parser has `parser.line_buf == b"\xEF\xBB\xBE"`, and the second has `parser.line_buf == b"\xEF\xEF\xBB\xBF"`.
  - `command`: `cargo test -p camel-component-http --lib sse_parser_partial_non_bom_prefixes_match_single_chunk`
  - `expected`: PASS before fix (regression guard verifying held-byte replay and CRLF handling preserve single-chunk equivalence); MUST PASS after fix.

- Test 4 (`Partial non-BOM prefix preserved verbatim` — field-line bound enforcement):
  - `name`: `sse_parser_partial_bom_prefix_enforces_field_line_bound`
  - `setup`: Three fresh `SseFrameParser::new(1024)` instances and `let limit = super::MAX_FIELD_LINE_BYTES;` (`65536`).
  - `action`:
    (1) Exact-cap chunked run: push `b"\xEF\xBB"`, then push `&vec![b'a'; limit - 2]`.
    (2) Overflow chunked run: push `b"\xEF\xBB"`, then push `&vec![b'a'; limit - 1]`.
    (3) Overflow single-chunk baseline: build `buf = [0xEF, 0xBB]` followed by `limit - 1` copies of `b'a'`, and push `&buf`.
  - `assert`: Run (1) returns `Ok(vec![])` with `parser.line_buf.len() == limit`. Runs (2) and (3) both return `Err(CamelError::Io(message))` with `message == super::OVERSIZE_FIELD_LINE_MESSAGE`, and `parser.line_buf.len() == limit + 1`.
  - `command`: `cargo test -p camel-component-http --lib sse_parser_partial_bom_prefix_enforces_field_line_bound`
  - `expected`: PASS before fix (regression guard verifying replayed `[0xEF, 0xBB]` bytes count toward `MAX_FIELD_LINE_BYTES`); MUST PASS after fix.

- Test 5 (`Chunked BOM stripped across arbitrary boundaries` — strict UTF-8 rejection `b-prime:sse:utf8`):
  - `name`: `sse_parser_chunked_bom_preserves_strict_utf8_rejection`
  - `setup`: Stream `b"\xEF\xBB\xBFdata: \xFF\xFE\n\n"` across three chunked schedules:
    `[b"\xEF", b"\xBB\xBF", b"data: \xFF\xFE\n\n"]`,
    `[b"", b"\xEF\xBB", b"\xBFdata: \xFF\xFE\n\n"]`, and
    `[b"\xEF", b"\xBB", b"\xBF", b"data: \xFF\xFE\n\n"]`.
  - `action`: Feed each schedule into a fresh `SseFrameParser::new(1024)`.
  - `assert`: Prefix pushes return `Ok(vec![])`, and the final push returns `Err(CamelError::Io(message))` where `message == super::INVALID_UTF8_MESSAGE` (exact message equality required by `SseCore::record_parser_error` for `b-prime:sse:utf8`).
  - `command`: `cargo test -p camel-component-http --lib sse_parser_chunked_bom_preserves_strict_utf8_rejection`
  - `expected`: FAIL before fix (leaked BOM turns `data:` into unknown field `"\u{FEFF}data"`, silently returning `Ok(vec![])` instead of `Err(CamelError::Io(INVALID_UTF8_MESSAGE))`); PASS after fix.

- Test 6 (`EOF during partial BOM prefix discards cleanly`):
  - `name`: `sse_parser_eof_during_partial_bom_prefix_discards_cleanly`
  - `setup`: Three fresh `SseFrameParser::new(1024)` instances.
  - `action`:
    (1) Push `b"\xEF"`, call `finish()`, then push `b"data: after\n\n"`.
    (2) Push `b"\xEF"`, push `b"\xBB"`, call `finish()`, then push `b"data: after\n\n"`.
    (3) Push `b""`, push `b"\xEF"`, push `b""`, push `b"\xBB"`, call `finish()`, then push `b"\xEF\xBB\xBF"`.
  - `assert`: Every pre-EOF push and every `finish()` returns `Ok(vec![])` with `parser.line_buf.is_empty()` immediately after `finish()`; runs (1) and (2) subsequently emit `[SseFrame::Event]` with `data == "after"` (no stale `0xEF` or `0xEF 0xBB` prefix leaked); run (3) records `parser.line_buf == b"\xEF\xBB\xBF"` (confirming `finish()` sets `BomState::Done` and does not re-arm BOM stripping).
  - `command`: `cargo test -p camel-component-http --lib sse_parser_eof_during_partial_bom_prefix_discards_cleanly`
  - `expected`: PASS before fix (regression guard ensuring `finish()` transitions `SawEf`/`SawEfBb` to `Done` so held bytes never leak); MUST PASS after fix.

- Test 7 (`Non-BOM stream has no prefix buffering delay`):
  - `name`: `sse_parser_non_bom_start_has_no_buffering_delay`
  - `setup`: Two fresh `SseFrameParser::new(1024)` instances.
  - `action`: On parser (1), push the 2-byte chunk `b":\n"`. On parser (2), push `b""`, then push `b":\n"`.
  - `assert`: Parser (1) returns `Ok(vec![SseFrame::Comment])` immediately on the 2-byte push. Parser (2) returns `Ok(vec![])` on `b""` and `Ok(vec![SseFrame::Comment])` immediately on `b":\n"`.
  - `command`: `cargo test -p camel-component-http --lib sse_parser_non_bom_start_has_no_buffering_delay`
  - `expected`: PASS before fix (regression guard verifying `BomState` adds zero buffering delay for non-BOM streams); MUST PASS after fix.

- Existing tests (preserved scenarios `One BOM stripped at start`, `BOM mid-stream not stripped`, `Mixed line endings`, plus full crate integration surface):
  - `name`: `sse_parser_bom_stripped_only_at_stream_start` and `sse_parser_crlf_cr_lf_equivalent` (existing in `crates/components/camel-http/src/sse_tests.rs`) plus the full `camel-component-http` lane
  - `setup`: Existing tests in `crates/components/camel-http/src/sse_tests.rs` and `crates/components/camel-http/tests/`
  - `action`: Run full `camel-component-http` test suite
  - `assert`: All unit and integration tests pass with zero failures
  - `command`: `cargo test -p camel-component-http`
  - `expected`: PASS after fix (3 new tests fail before fix, all tests pass after fix).

**Acceptance:**
- `cargo test -p camel-component-http` exits 0 with all 7 new tests and all existing `camel-component-http` tests passing.
- `cargo fmt --check --all` exits 0.
- `cargo clippy -p camel-component-http --all-targets -- -D warnings` exits 0.
- `cargo xtask lint-unwrap` exits 0 (no `.unwrap()` introduced in `sse.rs` or `sse_tests.rs`).
- `cargo xtask lint-glob-imports` exits 0.
- `git diff --name-only` touches only `crates/components/camel-http/src/sse.rs` and `crates/components/camel-http/src/sse_tests.rs` (plus `openspec/changes/sse-chunked-bom/tasks.md` checkbox when marked done after review).

- [x] 1.1
