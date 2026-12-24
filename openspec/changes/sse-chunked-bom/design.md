# Design: sse-chunked-bom

## Approach

Replace `first_chunk: bool` on `SseFrameParser` (`crates/components/camel-http/src/sse.rs`) with an allocation-free 4-state enum representing stream-initial UTF-8 BOM (`0xEF 0xBB 0xBF`) resolution:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BomState {
    /// No non-empty stream bytes observed yet.
    Start,
    /// First non-empty stream byte was `0xEF`.
    SawEf,
    /// First two non-empty stream bytes were `0xEF, 0xBB`.
    SawEfBb,
    /// Stream-initial BOM check is resolved (stripped or ruled out).
    Done,
}
```

Extract the existing per-byte framing body of `SseFrameParser::push()` (`cr_pending` handling, `\r`/`\n` line dispatch via `take_line`, `line_buf.push`, and `check_line_bound`) into a private helper:

```rust
fn feed_byte(&mut self, byte: u8, frames: &mut Vec<SseFrame>) -> Result<(), CamelError>
```

`SseFrameParser::push(&mut self, chunk: &[u8])` iterates over `&byte` in `chunk`:

- Empty chunks (`&[]`) perform zero iterations and leave `bom_state` untouched, so any number of leading or interleaved empty chunks before or inside a BOM do not prematurely resolve BOM detection.
- `BomState::Done` calls `self.feed_byte(byte, &mut frames)?` directly.
- `BomState::Start`:
  - `0xEF` transitions to `BomState::SawEf` without feeding `byte`.
  - Any other byte transitions to `BomState::Done` and immediately calls `self.feed_byte(byte, &mut frames)?` (zero buffering delay for non-BOM streams).
- `BomState::SawEf`:
  - `0xBB` transitions to `BomState::SawEfBb` without feeding `byte`.
  - Any other byte transitions to `BomState::Done`, replays `self.feed_byte(0xEF, &mut frames)?`, and calls `self.feed_byte(byte, &mut frames)?`.
- `BomState::SawEfBb`:
  - `0xBF` transitions to `BomState::Done` and discards the 3 matched BOM bytes.
  - Any other byte transitions to `BomState::Done`, replays `self.feed_byte(0xEF, &mut frames)?` and `self.feed_byte(0xBB, &mut frames)?`, and calls `self.feed_byte(byte, &mut frames)?`.

### Edge-case semantics

- **Chunked BOM followed by `\r`, `\n`, `:`, or `data:`**: Once `0xBF` transitions `SawEfBb -> Done`, the very next byte (in the same or a later chunk) feeds into an empty `line_buf` with `cr_pending == false`, matching single-chunk parsing identically (including CRLF split across chunks after the BOM).
- **Second BOM**: Because `BomState::Done` is terminal for the stream, a second `0xEF 0xBB 0xBF` immediately after the stripped BOM (`\xEF\xBB\xBF\xEF\xBB\xBFdata: a\n\n`) or inside event data passes through verbatim.
- **Divergent partial prefixes**: Inputs such as `[0xEF, 0x00]`, `[0xEF, b'\r', b'\n']`, `[0xEF, 0xEF, 0xBB, 0xBF]`, or `[0xEF, 0xBB, 0xBE]` replay held bytes through `feed_byte` in exact stream order. Because `line_buf` is empty before `Done`, replaying 1–2 bytes plus the current byte produces at most 3 bytes in `line_buf` (always within `MAX_FIELD_LINE_BYTES` and never a `data:` prefix), while running `feed_byte` uniformly guarantees exact parity with single-chunk parsing for line endings, bounds, and field handling.
- **EOF (`finish()`)**: `SseFrameParser::finish()` sets `self.bom_state = BomState::Done` alongside clearing `line_buf`, `data`, `event`, `id`, `id_over_cap`, `retry_ms`, and `cr_pending`, returning `Ok(Vec::new())`. If EOF occurs in `SawEf` or `SawEfBb`, the 1–2 held bytes form an unterminated line with no delimiter; discarding them matches single-chunk EOF behavior (ADR-0102 §5) and prevents stale prefix bytes from leaking if a caller invokes `finish()`.
- **Strict UTF-8, bounds, reconnects, and retry budget**: Unchanged. `SseCore::run_stream_once` instantiates a fresh `SseFrameParser::new(...)` per HTTP response stream (ADR-0102 §3), partial BOM chunks return `Ok(vec![])` so they reset the idle timeout without resetting the retry attempt budget, and `data:` payloads after a chunked BOM keep strict UTF-8 validation (`b-prime:sse:utf8`, ADR-0102 §6) and `maxEventBytes` enforcement (`b-prime:sse:oversize`, ADR-0102 §4).

## Affected crates

- `camel-component-http`: `crates/components/camel-http/src/sse.rs` (`BomState`, `SseFrameParser::push`, `SseFrameParser::feed_byte`, `SseFrameParser::finish`) and `crates/components/camel-http/src/sse_tests.rs` (unit tests).

## Architecture boundaries

The change stays wholly inside the Components layer (`camel-component-http`) on the data-plane ingress parser. It preserves the data/control plane split (ADR-0001, ADR-0002), route-supervised consumer failure (ADR-0007), bounded untrusted input handling (ADR-0032), back-pressure without internal channels (ADR-0044), and the `sse:` consumer contract (ADR-0102). No Runtime, DSL, Services, Languages, or Functions crate is modified.

## Alternatives considered

- **Fixed-size prefix buffer (`bom_buf: [u8; 3]`, `bom_len: u8`, `bom_done: bool`)**: Larger and permits unreachable states (`bom_len > 3` or non-BOM bytes stored while `!bom_done`). The 4-variant `BomState` enum makes invalid states unrepresentable in 1 byte.
- **Unconditionally buffer the first 3 stream bytes**: Rejected because non-BOM streams with short initial chunks (such as `:\n`) would stall waiting for a third byte instead of dispatching immediately.
- **Inspect `line_buf` in `take_line()` on the first line**: Rejected because a BOM followed immediately by `\r`/`\n` would have to be special-cased as an empty line rather than an unknown field, coupling BOM decoding to line termination.
