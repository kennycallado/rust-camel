# Design: file-nonregular-append

## Approach

### Producer open audit (design input)

All producer opens in `crates/components/camel-file/src/lib.rs`:

| Site | Strategy | Current options | Opens existing path? | Decision |
|---|---|---|---|---|
| `lib.rs:1241` | `Fail` | `write+create_new` + `O_NOFOLLOW` (`open_options_no_follow`) | No — `O_CREAT|O_EXCL` fails `EEXIST` on any existing entry, FIFO included | Keep unchanged |
| `lib.rs:1269` | `Append` | `append+create` + `O_NOFOLLOW` | Yes — opens an existing FIFO and blocks | Switch to nonblocking + `fstat` regular check |
| `lib.rs:1337` | done file | `write+create+truncate` + `O_NOFOLLOW` | Yes — opens an existing FIFO and blocks | Switch to nonblocking + `fstat` regular check |
| `atomic_write.rs:76` | `Override`/`TryRename` temp | `write+create_new` + `O_NOFOLLOW` | No — `create_new` fails on an existing entry; the rename replaces a FIFO leaf without opening it | Keep unchanged |

So the change touches the two producer opens that can open an existing path:
the `Append` branch and the `doneFileName` marker open. The `Fail` and
atomic-write opens use `create_new(true)` and never open an existing entry.

### Helper in `path_guard.rs`

Add `open_regular_file_no_follow_nonblocking(opts: &OpenOptions, path,
operation)` (by reference: the builder chain yields `&mut OpenOptions`, which
coerces to `&OpenOptions`, and `open` takes `&self`):

1. `opts.open(path).await` — the caller builds `opts` from
   `open_options_no_follow_nonblocking()` (Unix: `O_NOFOLLOW | O_NONBLOCK`) and
   adds `append+create` (Append) or `write+create+truncate` (done file).
2. On Unix, `file.metadata().await` (fstat on the opened handle, not a path
   re-lookup) and reject `!meta.file_type().is_file()` with
   `CamelError::ProcessorError` naming the operation and the path (no secrets).
3. On non-Unix, return the opened file unchanged (the plain open fallback in
   `open_options_no_follow_nonblocking` is unchanged; the metadata check is
   `#[cfg(unix)]`, matching `open_consumer_active_file`).
4. Open errors keep `CamelError::from(io::Error)`; a FIFO with no reader
   therefore returns `CamelError::Io` carrying the platform `ENXIO` message
   (`No such device or address (os error 6)`) immediately.

Both call sites keep their existing `tokio::time::timeout(config.write_timeout,
...)` wrapper around the open (bounded caller wait); the `fstat` runs inside the
same timeout. No sleeps are added.

### Bounds and limits

`write_timeout` bounds the caller's wait around the open and the metadata
check. It does not bound the lifetime of an already-started blocking syscall:
tokio's file open runs on the blocking pool, and a dropped future leaves that
task running. `O_NONBLOCK` makes FIFO opens return immediately (ENXIO without a
reader; success with a reader), and the post-open `fstat` rejects the handle.
Device opens are not guaranteed to be nonblocking under `O_NONBLOCK` (see
`path_guard.rs:67-71`); such a device can still hold a blocking-pool thread
until the syscall returns. The handle type check rejects the device after the
open returns. This limit is recorded in the spec delta design note and in
CONTEXT.md; it is unchanged from the consumer path's documented behavior.

### Probe evidence (design-time, 2027-01-01)

Python probe in `/home/shared/tmp` on this host:

- blocking `O_WRONLY|O_CREAT|O_APPEND` open on a FIFO with no reader did not
  return within 2 s (current Append behavior; child killed);
- the same open with `O_NONBLOCK` returned `errno 6` (`No such device or
  address`, ENXIO) immediately;
- with a nonblocking read end held open (reader present), the nonblocking write
  open succeeded and `fstat` reported `S_ISFIFO` (not `S_ISREG`) — the
  `ProcessorError` path;
- a regular file opened with `O_NONBLOCK` appends (`old` + `new` = `oldnew`) and
  `fstat` reports `S_ISREG`;
- the done-file flags (`O_WRONLY|O_CREAT|O_TRUNC|O_NONBLOCK`) on a FIFO with no
  reader returned ENXIO immediately.

### Spec delta decision

Delta adds one requirement to `file-component` (**Producer existing-path open
confinement**) and MODIFIES the existing **Consumer active-file open
confinement** requirement: the consumer text keeps its behavior and drops the
stale clause "the producer's flag set is unchanged". The new requirement states
that the producer opens `Append` and `doneFileName` targets with
`O_NOFOLLOW | O_NONBLOCK` (Unix), rejects a non-regular opened handle with
`ProcessorError` naming path and operation, fails promptly with the open error
(`ENXIO`) when there is no reader, bounds the caller's wait with `write_timeout`
(not the lifetime of an already-started blocking syscall; device opens may
remain blocking under `O_NONBLOCK`), leaves regular-file append and done-file
behavior unchanged, and leaves non-Unix behavior unchanged. Canonical specs are
not edited here; archive syncs the delta.

### Tests (red-first, deterministic, no sleeps)

All tests live in `src/lib.rs` `#[cfg(test)] mod tests` beside the existing
`consumer_open_fifo_rejected_without_blocking_unix`.

1. `producer_append_fifo_no_reader_rejected_without_blocking_unix` (Unix):
   parent creates a tempdir with `mkfifo` at `pipe`, spawns the current test
   binary with `--exact tests::producer_fifo_probe_child --nocapture
   --test-threads=1` (Rust's harness captures successful test stdout without
   `--nocapture`, as the existing consumer probe at `lib.rs:3780-3803` does)
   and env `CAMEL_FILE_PRODUCER_FIFO_PROBE_MODE=append` +
   `CAMEL_FILE_FIFO_PROBE_DIR`, `kill_on_drop(true)`, and awaits `cmd.output()`
   inside a 3 s `tokio::time::timeout`. Asserts the child exits 0 and stdout
   contains `PRODUCER_FIFO_PROBE_OK`. Red on the old code: the child's Append
   open blocks 30 s (default `writeTimeout`), the 3 s timeout fires, and the
   parent fails (child killed on drop). Green after the fix: child returns at
   once. The parent teardown is `tempfile::tempdir` drop; the child is killed
   on timeout so no blocked worker survives.
2. `producer_fifo_probe_child` (Unix): reads env mode; returns immediately when
   `CAMEL_FILE_PRODUCER_FIFO_PROBE_MODE` is unset so it is a no-op in a normal
   full-suite run (same pattern as `fifo_probe_child` at `lib.rs:3808-3811`).
   - mode `append`: creates the producer for
     `file:{dir}?fileExist=Append` (default 30 s `writeTimeout`), `oneshot`
     with header `CamelFileName=pipe`; asserts the result is `Err(CamelError::Io(msg))`
     where `msg` contains the platform ENXIO text
     `std::io::Error::from_raw_os_error(libc::ENXIO).to_string()`, asserts it
     does not contain `"Timeout"`; prints `PRODUCER_FIFO_PROBE_OK`.
   - mode `done`: writes body `"payload"` with `fileExist=Override`,
     `fileName=body.txt`, `doneFileName=marker` where `marker` is the FIFO;
     asserts `Err(CamelError::Io(msg))` with the same ENXIO text and no
     `"Timeout"`; then asserts `body.txt` content equals `"payload"` (the marker
     write runs after the body write and its failure does not roll back the
     body) and that `marker` is still a FIFO; prints `PRODUCER_FIFO_PROBE_OK`.
3. `producer_done_file_fifo_no_reader_rejected_without_blocking_unix` (Unix):
   same parent/child harness as (1) with mode `done` (spawns the same child
   test name with `--nocapture`; marker FIFO in a tempdir, regular `body.txt`
   written by the child or parent). 3 s timeout; asserts success and marker.
4. `producer_append_fifo_with_reader_rejected_with_processor_error_unix`
   (Unix, in-process, no hang possible): creates a FIFO, opens a reader fd with
   `libc::open(O_RDONLY | O_NONBLOCK)` (reader present so the write open
   succeeds), runs the producer Append `oneshot` with a nonempty text body
   `"attacker bytes"`; asserts `Err(CamelError::ProcessorError(msg))`, `msg`
   contains the FIFO path display string and `"append"`. Then reads the reader
   fd nonblocking and asserts zero bytes reached the FIFO (the nonempty payload
   makes a write-before-check regression observable); closes both fds and drops
   the tempdir. Red on the old code (the append succeeds and returns `Ok`).
5. `producer_done_file_fifo_with_reader_rejected_with_processor_error_unix`
   (Unix, in-process): creates a FIFO marker with a reader held open via
   `libc::open(O_RDONLY | O_NONBLOCK)`, regular body `fileName=body.txt`,
   `doneFileName=marker`, nonempty text body `"payload"`; asserts
   `Err(CamelError::ProcessorError(msg))` whose message contains the marker
   path display string and `"done"` (the marker operation) — this fails if the
   marker open omits the handle-type check; then asserts the body file contains
   the body and the reader got zero marker bytes; closes both fds and drops the
   tempdir.
6. `producer_regular_append_and_done_file_still_work`: regular-file append
   yields `"old"` + `"new"` = `"oldnew"` (existing
   `test_file_producer_file_exist_append` also stays); a second producer with
   `doneFileName=marker` and a PREPOPULATED nonempty regular marker file
   (`"stale-marker"`) writes the body and leaves the marker file present with
   empty content (fails if `truncate(true)` is omitted); a third producer with
   `doneFileName=fresh-marker` where the marker path is ABSENT creates the body
   file and an empty `fresh-marker` (fails if `create(true)` is omitted).
7. Non-Unix: `#[cfg(unix)]` on the FIFO tests; production helper's metadata
   check is `#[cfg(unix)]` and the non-Unix branch keeps the plain open. Inspect
   installed targets from the active rustc sysroot
   (`ls "$(rustc --print sysroot)/lib/rustlib"`; no `rustup` in the Nix shell,
   and the WASI target is not supported by tokio's `fs` feature). If a supported
   non-Unix target (e.g. `x86_64-pc-windows-msvc`) is installed, run
   `cargo check -p camel-component-file --target <target>`; otherwise record the
   code-path audit (`#[cfg(not(unix))] let _ = operation;`) and that no
   Unix-only API is called outside `cfg(unix)`.

Red evidence is recorded by running test 1 and test 4 before the implementation
change (test 1 hits the 3 s parent timeout, test 4 returns `Ok`).

### CONTEXT.md

Update the `fileExist` and `doneFileName` bullets: the producer opens of
existing paths use `open_options_no_follow_nonblocking` plus a regular-file
`fstat` check; a non-regular target is rejected with `ProcessorError`; a FIFO
with no reader fails promptly with `ENXIO`; device opens that block under
`O_NONBLOCK` remain a documented limit. Correct the consumer section sentence
"The producer's flag set (`open_options_no_follow`) is unchanged" so both paths
describe the new producer contract (only `Fail` and atomic-write `create_new`
opens keep `open_options_no_follow`).

## Affected crates

- `camel-component-file`: `src/path_guard.rs` (new helper), `src/lib.rs`
  (Append + done-file opens, tests), `CONTEXT.md`.

## Architecture boundaries

Components layer only. No Runtime, DSL, Services, Language, or Function change.
Path confinement helpers stay in `camel-file`'s private `path_guard` module.
ADR-0109 (file-path race accepted residual) is unchanged: the added
`O_NONBLOCK` and `fstat` check narrow resource exposure on a non-regular entry
and do not alter confinement or the concurrent-symlink residual. The error
contract follows ADR-0016 strict rejection (ProcessorError, no silent skip).

## Alternatives considered

- **Add `O_NONBLOCK` only, no `fstat`:** a FIFO with a live reader would open;
  without the type check the write could deliver bytes into the FIFO or return
  `EAGAIN` instead of rejecting the non-regular target. Rejected.
- **Map ENXIO to ProcessorError:** loses the literal ENXIO signal the ruling
  names and changes the existing `CamelError::from(io::Error)` behavior for all
  open errors. Rejected; the open error propagates unchanged.
- **Switch the `Fail` and atomic-write opens too:** they already use
  `create_new` and cannot open an existing FIFO. Rejected (no behavior change
  to justify).
