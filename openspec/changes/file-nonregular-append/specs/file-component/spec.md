## ADDED Requirements

### Requirement: Producer existing-path open confinement

The camel-file producer SHALL open a target that may already exist
(`fileExist=Append` and the `doneFileName` marker write) on Unix with
`O_NOFOLLOW | O_NONBLOCK`. After the open returns, the producer SHALL verify
from the opened handle's metadata (fstat) that the handle is a regular file and
SHALL reject any non-regular handle with `CamelError::ProcessorError` whose
message names the path and the operation. A FIFO with no reader SHALL fail
promptly with the non-blocking open error (`ENXIO`, surfaced as
`CamelError::Io`). A regular-file append SHALL keep its existing behavior (the
body is appended to the existing content), and the done-file marker write
SHALL keep its existing behavior (it runs after the body write, and a marker
failure does not roll back the body). The producer opens that use `create_new`
(`Fail`, atomic-write temp file) SHALL stay unchanged. On non-Unix platforms
the plain open fallback SHALL stay unchanged. `write_timeout` SHALL bound the
caller's wait around the open and the metadata check; it does not bound the
lifetime of an already-started blocking syscall, and device opens that still
block under `O_NONBLOCK` can hold a blocking-pool thread until the syscall
returns (the handle check rejects them once the open returns).

#### Scenario: FIFO append target with no reader rejected without blocking (Unix)

- **GIVEN** (on Unix) a producer base directory containing a FIFO with no
  reader at the `CamelFileName` target
- **WHEN** the producer processes a write with `fileExist=Append`
- **THEN** the write returns `CamelError::Io` carrying the platform `ENXIO`
  message promptly (not a timeout error), no blocked blocking-pool worker
  remains for that open, and no body bytes are written to the FIFO

#### Scenario: FIFO append target with a reader rejected by handle type (Unix)

- **GIVEN** (on Unix) a producer base directory containing a FIFO with a reader
  held open at the `CamelFileName` target
- **WHEN** the producer processes a write with `fileExist=Append`
- **THEN** the producer returns `CamelError::ProcessorError` whose message names
  the target path and the operation, and writes no body bytes

#### Scenario: FIFO done-file target with no reader rejected without blocking (Unix)

- **GIVEN** (on Unix) a producer base directory with a regular body target and
  a FIFO with no reader at the `doneFileName` marker path
- **WHEN** the producer processes a write that creates the done-file marker
- **THEN** the marker open returns `CamelError::Io` carrying the platform
  `ENXIO` message promptly and does not block, the body file keeps the written
  body, and the FIFO stays a FIFO

#### Scenario: FIFO done-file target with a reader rejected by handle type (Unix)

- **GIVEN** (on Unix) a producer base directory with a regular body target and
  a FIFO with a reader held open at the `doneFileName` marker path
- **WHEN** the producer processes a write that creates the done-file marker
- **THEN** the marker open returns `CamelError::ProcessorError` whose message
  names the marker path and the operation, the body file keeps the written
  body, and no body or marker bytes are written to the FIFO

#### Scenario: Regular-file append and done-file marker still work

- **GIVEN** a producer base directory containing a regular file with existing
  content
- **WHEN** the producer processes a write with `fileExist=Append`, and a second
  write with a regular `doneFileName` marker whose path already holds a
  nonempty regular file
- **THEN** the first write appends the body to the existing content, and the
  second write creates the body file with the body and truncates the marker
  file at the done-file path to empty

## MODIFIED Requirements

### Requirement: Consumer active-file open confinement

The camel-file consumer SHALL open the active file without following a
symlink in the final path component (Unix: `O_NOFOLLOW | O_NONBLOCK`, via a
consumer open helper). `O_NONBLOCK`
prevents a FIFO open from waiting for a writer; it does not make device opens
nonblocking. After opening, the consumer SHALL verify from the opened handle
that the file is a regular file (Unix) and reject any non-regular handle
before reading, so a symlink leaf fails at open and a FIFO, device, or
directory fails by type check. On failure
the file is not delivered, the read lock is released (an in-process lock is
removed; a renamed lock file is renamed back — restoration is attempted, not
guaranteed), and the poll continues. The scan-time symlink skip and the
behavior for normal regular files SHALL remain unchanged. On non-Unix
platforms the plain open fallback remains.

#### Scenario: Symlink leaf at open time fails the read (Unix)

- **GIVEN** (on Unix) a poll directory containing a regular file and an
  outside file, where the candidate path is a symlink to the outside file
  presented to the consumer open after scan
- **WHEN** the consumer opens the candidate
- **THEN** the open fails closed (no exchange is produced), the outside file
  is not read into an exchange, and a rename lock is restored (attempted) or
  an in-process lock is removed

#### Scenario: FIFO is rejected without blocking (Unix)

- **GIVEN** (on Unix) a FIFO at the candidate path
- **WHEN** the consumer opens the candidate with a short read timeout
- **THEN** the open completes promptly and the FIFO is rejected as a
  non-regular file (no exchange is produced), rather than timing out or
  blocking

#### Scenario: Normal regular file is read

- **GIVEN** a poll directory containing a regular file
- **WHEN** the consumer polls
- **THEN** the exchange body equals the file content
