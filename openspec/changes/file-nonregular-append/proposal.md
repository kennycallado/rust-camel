# Proposal: file-nonregular-append

## Why

`fileExist=Append` opens the target with `open_options_no_follow()`, which sets
`O_NOFOLLOW` only. If a FIFO sits at the target path, the write-only open blocks
on the blocking pool waiting for a reader. The surrounding `write_timeout` drops
the caller's future, but the blocking-pool task keeps waiting. A FIFO without a
reader therefore parks a blocking-pool thread without bound. The consumer
already uses `open_options_no_follow_nonblocking()` and a regular-file `fstat`
check (`path_guard.rs`), so the two paths disagree. GitHub AI Scan alert #22 (bd
`rc-fxx5e`, e_opus ruling T5, ADR-0109 keeps the threat low but calls for a
deterministic consistency fix) tracks this.

## What Changes

- The `fileExist=Append` open and the `doneFileName` marker open use
  `open_options_no_follow_nonblocking()` (Unix: `O_NOFOLLOW | O_NONBLOCK`).
- After the open, the producer verifies the opened handle is a regular file from
  its metadata (`fstat`) and rejects a non-regular handle with
  `CamelError::ProcessorError`, naming the path and the operation.
- A FIFO with no reader fails promptly with the non-blocking open error
  (`ENXIO`, `CamelError::Io`).
- `crates/components/camel-file/CONTEXT.md` documents the new producer-open
  contract.
- Canonical spec `file-component` gains one requirement for producer
  existing-path opens and modifies the consumer requirement to drop the stale
  "producer's flag set is unchanged" clause.

Excluded: the `Fail` and atomic-write temp opens (`create_new(true)` already
fails `EEXIST` on an existing FIFO and never opens an existing entry), symlink
confinement rules (unchanged), descriptor-relative confinement (ADR-0109
`rc-5izks`), non-Unix open behavior (unchanged).

## Acceptance criteria

- A FIFO with no reader at the append target returns `CamelError::Io` carrying
  the platform `ENXIO` message promptly; the test process does not hold a
  blocked blocking-pool thread.
- A FIFO with no reader at the done-file target returns `CamelError::Io`
  carrying the platform `ENXIO` message promptly.
- A FIFO with a reader held open returns `ProcessorError` naming the path and
  the operation.
- A regular-file append still appends the body to the existing content; the
  done-file marker is still created.
- Non-Unix builds keep the plain open path and compile.

## Risk budget

Low. The change alters only producer opens of an existing path in
`camel-component-file`. Error variants for the non-regular rejection are new
(`ProcessorError`); open errors keep `CamelError::from(io::Error)` and now
surface `ENXIO` immediately instead of timing out. `write_timeout` bounds the
caller's wait only, not an already-started blocking syscall; device opens that
still block under `O_NONBLOCK` are a documented limit. ADR-0109 residual
windows are unchanged.
