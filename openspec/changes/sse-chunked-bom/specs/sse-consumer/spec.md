## MODIFIED Requirements

### Requirement: Stream charset handling

The consumer SHALL strip at most one leading UTF-8 BOM (`0xEF 0xBB 0xBF`) at
stream start regardless of how stream bytes are split across chunks (including
empty chunks and partial BOM boundaries), SHALL process non-BOM prefixes
verbatim with chunk-boundary equivalence to single-chunk parsing, and SHALL
accept CRLF, CR, and LF line endings interchangeably.

#### Scenario: One BOM stripped at start

- **GIVEN** a stream that begins with a UTF-8 BOM followed by an event
- **WHEN** the event is framed
- **THEN** the body contains the event data without the BOM

#### Scenario: Chunked BOM stripped across arbitrary boundaries

- **GIVEN** a stream that begins with a UTF-8 BOM (`0xEF 0xBB 0xBF`) followed
  by an event, comment, or line ending (`\r`, `\n`, `\r\n`), delivered with
  leading or interleaved empty chunks or split across chunk boundaries (1+2,
  2+1, or byte-by-byte)
- **WHEN** the chunks are fed incrementally to the parser
- **THEN** the leading BOM is stripped and the resulting frames match
  single-chunk parsing identically

#### Scenario: Second BOM immediately after leading BOM not stripped

- **GIVEN** a stream that begins with two consecutive UTF-8 BOM sequences
  (`\xEF\xBB\xBF\xEF\xBB\xBF`) followed by SSE lines, delivered in one chunk
  or split across chunks
- **WHEN** the stream is framed
- **THEN** only the first BOM is stripped and the second BOM is preserved
  verbatim as stream bytes

#### Scenario: Partial non-BOM prefix preserved verbatim

- **GIVEN** a stream whose leading bytes partially match a UTF-8 BOM
  (`[0xEF]` followed by a byte other than `0xBB`, or `[0xEF, 0xBB]` followed
  by a byte other than `0xBF`), delivered across chunk boundaries
- **WHEN** the diverging byte arrives
- **THEN** the held prefix bytes and the diverging byte are processed
  verbatim in stream order, producing frames and errors identical to
  single-chunk parsing

#### Scenario: EOF during partial BOM prefix discards cleanly

- **GIVEN** a stream containing only `[0xEF]` or `[0xEF, 0xBB]` across one or
  more chunks followed by EOF
- **WHEN** the stream finishes
- **THEN** no frames are emitted, no error is raised, and no pending BOM
  prefix state remains

#### Scenario: Non-BOM stream has no prefix buffering delay

- **GIVEN** a stream whose first non-empty byte is not `0xEF` (for example a
  comment `:\n`)
- **WHEN** those bytes are pushed in a chunk of fewer than 3 bytes
- **THEN** the bytes are processed immediately without waiting for additional
  bytes

#### Scenario: BOM mid-stream not stripped

- **GIVEN** a stream where a BOM-like byte sequence appears in the middle of
  an event's data
- **WHEN** the event is framed
- **THEN** the bytes are preserved verbatim in the body

#### Scenario: Mixed line endings

- **GIVEN** a stream where one event uses CRLF, the next CR, and the next
  LF line endings
- **WHEN** the events are framed
- **THEN** all three events frame identically to their LF-only equivalents
