# Proposal: sse-chunked-bom

## Why

In `camel-component-http` (`crates/components/camel-http/src/sse.rs`), `SseFrameParser::push()` clears `self.first_chunk = false` unconditionally on the first call, even when `chunk.len() < 3` (tracked as bd `rc-y1mcx`). When an HTTP event stream begins with an empty chunk (`&[]`) or splits the 3-byte UTF-8 BOM (`0xEF 0xBB 0xBF`) across chunks (1+2, 2+1, or byte-by-byte), the parser fails to strip the leading BOM and leaks those raw bytes into the first SSE line.

Because SSE framing matches exact field names (`data`, `event`, `id`, `retry`) and checks `line[0] == b':'` for comments, a leaked BOM turns a leading `data:` line into an unknown `"\u{FEFF}data"` field (silently dropping the event's first line) and turns a leading `:comment` line into a dropped unknown field (preventing the comment from resetting the resubscription retry budget). This violates chunk-boundary invariance for the stream-initial UTF-8 BOM rule in ADR-0102 and the `sse-consumer` capability spec.

## What Changes

**Included:**

- Replace `SseFrameParser::first_chunk: bool` in `crates/components/camel-http/src/sse.rs` with a stream-initial BOM state machine that tracks up to the first 3 non-empty bytes across arbitrary chunk boundaries (including empty chunks) before stripping `0xEF 0xBB 0xBF`.
- Process non-BOM first bytes (`!= 0xEF`) immediately with zero buffering delay, and replay divergent partial prefixes (`[0xEF]` or `[0xEF, 0xBB]`) verbatim through the standard byte path in exact equivalence to single-chunk parsing.
- Reset any pending BOM prefix state in `SseFrameParser::finish()` so EOF on a 1- or 2-byte stream discards the unterminated prefix cleanly.
- Add unit tests in `crates/components/camel-http/src/sse_tests.rs` covering leading and interleaved empty chunks, 1+2 / 2+1 / 1+1+1 BOM splits, BOM followed by `\r`/`\n`/`data:`/comment, second BOM preservation, partial non-BOM prefixes, EOF after 1–2 bytes, and equivalence to single-chunk parsing.

**Affected crates:**

- `camel-component-http` (`crates/components/camel-http/src/sse.rs`, `crates/components/camel-http/src/sse_tests.rs`)

**Explicitly excluded:**

- No changes to public APIs, `sse:` URI options, exchange headers, metric labels, or the resubscription loop.
- No changes to strict UTF-8 `data:` decoding (ADR-0102 §6), `maxEventBytes` / `MAX_FIELD_LINE_BYTES` bounds, or `http:`/`https:` producer paths.

## Acceptance criteria

- `SseFrameParser` strips at most one leading UTF-8 BOM (`0xEF 0xBB 0xBF`) across arbitrary chunk boundaries, including leading/interleaved empty chunks and 1+2, 2+1, and 1+1+1 splits.
- Streams starting with any byte other than `0xEF` incur zero prefix buffering delay.
- Partial BOM prefixes that diverge replay the held bytes and diverging byte verbatim with identical framing, line-ending, bound, and UTF-8 error outcomes as single-chunk parsing.
- `finish()` after `[0xEF]` or `[0xEF, 0xBB]` returns `Ok(vec![])` and leaves no pending BOM prefix state.
- Any second BOM (immediately following the stripped leading BOM or mid-stream) is preserved verbatim.
- Unit tests in `camel-component-http` verify all cases above; `cargo test -p camel-component-http` passes.

## Risk budget

- **Acceptable:** Replacing `first_chunk: bool` with a 1-byte `BomState` enum inside `pub(crate) struct SseFrameParser` (zero heap allocation, O(1) per byte).
- **Out of bounds:** Buffering non-BOM streams, weakening strict UTF-8 validation on `data:` payloads, altering line-ending or bound semantics, or touching other crates.
