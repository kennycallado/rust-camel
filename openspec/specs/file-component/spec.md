# file-component Specification

## Purpose
Path confinement in the camel-file producer. Every write whose target escapes
the configured base directory through an intermediate path component is
rejected, for every `fileExist` strategy, including symlinked escapes that
exist at validation time.
## Requirements
### Requirement: Producer path confinement across intermediate components

The camel-file producer SHALL reject any write whose target path leaves the
configured base directory through an intermediate path component, including
escapes via symlinked components that exist at validation time, for every
`fileExist` strategy (Fail, Append, Override, TryRename, Ignore) and for the
`doneFileName` marker write. Every symlinked intermediate component below the
original configured base directory SHALL be rejected, including symlinks that
resolve to a location inside the canonicalized base. For target paths whose
parent directories do not yet exist, the producer SHALL verify containment
against the nearest existing ancestor of the target. When parent directories
are auto-created, the producer SHALL re-verify containment after creation and
before the first file open or rename, and SHALL NOT write through a parent
that resolves outside the base. The base directory itself MAY be a symlink;
only components below the configured base are subject to symlink rejection.
Lexical rejections (absolute paths, `..` traversal, NUL bytes) remain
unchanged.

#### Scenario: Symlinked intermediate ancestor rejected on every write path

- **GIVEN** a producer base containing `link -> /outside` (symlink to a directory outside the base) and fileName `link/new/file.txt`
- **WHEN** the producer processes a write under any of Fail, Append, Override, or TryRename, or a write with a safe body path but a `doneFileName` resolving through `link`
- **THEN** the producer returns a confinement error naming the violation, no file is created outside the canonicalized base, and no directory (including auto-created parents) is created outside the canonicalized base

#### Scenario: Ignore strategy does not silently succeed through a symlink

- **GIVEN** a producer base containing `link -> /outside` and a fileName resolving through `link` to an already-existing file outside the base
- **WHEN** the producer processes the write with `fileExist=Ignore`
- **THEN** the producer returns a confinement error instead of the early no-op success return

#### Scenario: Nested new directories without symlinks still succeed

- **GIVEN** a producer base with no symlinks below it and fileName `a/b/c.txt`
- **WHEN** the producer processes the write with `autoCreate=true`
- **THEN** parents are created inside the base and the write succeeds

#### Scenario: In-base intermediate symlink also rejected (Unix)

- **GIVEN** (on Unix) a producer base containing a real directory `real/` and a symlink `alias -> real` inside the base, and fileName `alias/new/file.txt`
- **WHEN** the producer processes a write
- **THEN** the producer returns a confinement error, because `alias` is a symlinked component below the configured base, even though it resolves inside the canonicalized base

#### Scenario: Symlinked base directory remains usable

- **GIVEN** a producer whose configured base directory is itself a symlink to a real directory
- **WHEN** the producer processes a write to a symlink-free relative fileName
- **THEN** the write succeeds and confinement is enforced relative to the canonicalized base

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

### Requirement: Consumer move-target containment

The camel-file consumer's `move` option (the `move_to` configuration field)
SHALL validate the target directory chain below the configured base with the
producer's path-confinement helper (`validate_path_is_within_base`) before
creating directories and SHALL re-verify containment after `create_dir_all`
and before the rename, running the synchronous checks off the async executor.
When pre-validation finds any symlinked component below the configured base,
or a nearest existing ancestor that canonicalizes outside the canonicalized
base, the move SHALL be rejected: the file stays in its original location, no
exchange is produced, and no directory or file is created outside the base.
The no-outside-creation guarantee applies to symlinks present at
pre-validation only. A symlink present or planted at any point after
pre-validation (including before `create_dir_all` starts, during creation, or
after post-validation) remains the documented concurrent-race residual; if
post-validation fails there is no rename and no exchange, though directories
created during the race may remain. The check covers the target directory
chain (`base/move/...`), not the destination basename; the rename replaces a
destination leaf rather than following it. The base itself MAY be a symlink;
if the base cannot be canonicalized the move is rejected (fail closed). A
move into a symlink-free target inside the base SHALL still succeed,
including target directories that do not yet exist.

#### Scenario: Planted ancestor symlink rejects the move (Unix)

- **GIVEN** (on Unix) a poll directory with a symlink planted below the base
  pointing outside the base, configured `move` target traversing that symlink,
  and a regular file to process
- **WHEN** the consumer polls
- **THEN** the move is rejected, no exchange is produced, the file stays in
  the polled directory, no directory or file is created outside the base,
  and any held lock is released (in-process removed; rename lock restored,
  attempted)

#### Scenario: Normal move to a nonexistent nested directory succeeds

- **GIVEN** a poll directory with no symlinks below the base and a `move`
  target directory that does not exist yet
- **WHEN** the consumer polls
- **THEN** the target directory is created inside the base and the file is
  moved into it

#### Scenario: Nested move succeeds with a symlinked base

- **GIVEN** a configured base directory that is itself a symlink to a real
  directory, no symlinks below it, and a nonexistent nested `move` target
- **WHEN** the consumer polls
- **THEN** the target directory is created under the canonicalized base and
  the file is moved into it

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

