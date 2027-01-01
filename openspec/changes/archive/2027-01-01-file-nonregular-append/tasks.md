# Tasks: file-nonregular-append

## camel-component-file

### Task 1.1: Add red-first producer FIFO tests (Unix) and the guarded regression case

**Files:**
- `crates/components/camel-file/src/lib.rs` (modified — `#[cfg(test)] mod tests` only)

**Steps:**
1. In `src/lib.rs` `mod tests`, beside the existing
   `consumer_open_fifo_rejected_without_blocking_unix` / `fifo_probe_child`
   pair (`lib.rs:3759-3844`), add the six tests below. All FIFO tests carry
   `#[cfg(unix)]`. Reuse the existing helper patterns (`tempfile::tempdir()`,
   `libc::mkfifo`, `std::os::unix::fs::FileTypeExt::is_fifo`, `tokio::process::Command`
   with `kill_on_drop(true)`). Give every `unsafe` block a `// SAFETY:`
   comment matching the existing probe. Do NOT add sleeps.
2. Use a single env-driven child test `producer_fifo_probe_child` with
   variables `CAMEL_FILE_PRODUCER_FIFO_PROBE_MODE` (`append` or `done`) and
   `CAMEL_FILE_FIFO_PROBE_DIR`; when the mode variable is unset, return
   immediately (so the test is a no-op in the full suite).
3. In child mode `append`: build `FileComponent` endpoint
   `file:{dir}?fileExist=Append` with default `writeTimeout` (30 s), producer
   via `endpoint.create_producer(rt(), &ctx)`, exchange header
   `CamelFileName=pipe`, call `oneshot`; assert the result is
   `Err(CamelError::Io(msg))`, `msg` contains
   `std::io::Error::from_raw_os_error(libc::ENXIO).to_string()` and does NOT
   contain `"Timeout"`; print `PRODUCER_FIFO_PROBE_OK`.
4. In child mode `done`: build endpoint
   `file:{dir}?fileExist=Override&doneFileName=marker` (relative filename
   `marker`; the FIFO is created at `{dir}/marker`), exchange with
   `CamelFileName=body.txt` and body text `"payload"`; call
   `oneshot`; assert `Err(CamelError::Io(msg))` with the same ENXIO text and no
   `"Timeout"`; then assert `body.txt` content equals `"payload"` and
   `symlink_metadata(marker)` is still a FIFO; print `PRODUCER_FIFO_PROBE_OK`.
5. Parent test `producer_append_fifo_no_reader_rejected_without_blocking_unix`:
   mkfifo `pipe` in a tempdir; spawn `std::env::current_exe()` with args
   `["--exact", "tests::producer_fifo_probe_child", "--nocapture", "--test-threads=1"]`
   and env `CAMEL_FILE_PRODUCER_FIFO_PROBE_MODE=append`,
   `CAMEL_FILE_FIFO_PROBE_DIR=<tempdir>`, `kill_on_drop(true)`; await
   `cmd.output()` inside `tokio::time::timeout(Duration::from_secs(3), ...)`;
   assert the timeout did not elapse, child exit status is success, and stdout
   contains `PRODUCER_FIFO_PROBE_OK`.
6. Parent test `producer_done_file_fifo_no_reader_rejected_without_blocking_unix`:
   same harness with env mode `done` and a FIFO at `marker` in the tempdir;
   same 3 s timeout and assertions.
7. Test `producer_append_fifo_with_reader_rejected_with_processor_error_unix`:
   mkfifo `pipe`; open a reader fd with
   `libc::open(c_path, libc::O_RDONLY | libc::O_NONBLOCK)` (assert fd >= 0);
   run the Append producer `oneshot` with header `CamelFileName=pipe` and a
   NONEMPTY text body `"attacker bytes"`; assert
   `Err(CamelError::ProcessorError(msg))` where `msg` contains the `pipe` path
   display string and `"append"`; then read the reader fd nonblocking and
   assert zero bytes were delivered (the nonempty payload would otherwise be
   observable on the FIFO); close the reader fd and drop the tempdir.
8. Test `producer_done_file_fifo_with_reader_rejected_with_processor_error_unix`:
   regular `body.txt` write with `fileExist=Override` and `doneFileName=marker`
   where `marker` is a FIFO with a reader fd held open (same `libc::open`
   pattern) and the exchange carries a NONEMPTY text body `"payload"`; assert
   `Err(CamelError::ProcessorError(msg))` where `msg` contains the `marker`
   path display string and `"done"`; assert `body.txt` content equals the
   body; assert the reader got zero bytes; close the fd.
9. Test `producer_regular_append_and_done_file_still_work`: in one tempdir,
   (a) existing regular `append.txt` with content `"old"`, Append producer
   writes `"new"`, assert content `"oldnew"`; (b) a regular marker file
   `marker` prepopulated with `"stale-marker"`, Override producer writes body
   `"payload"` to `body.txt` with `doneFileName=marker`, assert write succeeds,
   `body.txt` equals `"payload"`, and `marker` exists with empty content;
   (c) a second Override producer with `doneFileName=fresh-marker` where the
   marker path does NOT exist, writes body `"second"` to `body2.txt`, assert
   write succeeds, `body2.txt` equals `"second"`, and `fresh-marker` exists
   with empty content (fails if `.create(true)` is dropped).

**Tests:** (executable spec — name, setup, action, assert)
- `producer_append_fifo_no_reader_rejected_without_blocking_unix`: tempdir with
  writerless FIFO `pipe` → spawn child probe mode `append` (3 s timeout) →
  child exits 0 within 3 s and stdout contains `PRODUCER_FIFO_PROBE_OK`;
  command `cargo test -p camel-component-file --lib producer_append_fifo_no_reader`; expected RED (timeout on pre-fix code).
- `producer_done_file_fifo_no_reader_rejected_without_blocking_unix`: tempdir
  with FIFO `marker` → spawn child probe mode `done` (3 s timeout) → child
  exits 0 within 3 s and stdout contains `PRODUCER_FIFO_PROBE_OK`;
  command `cargo test -p camel-component-file --lib producer_done_file_fifo_no_reader`; expected RED.
- `producer_append_fifo_with_reader_rejected_with_processor_error_unix`:
  FIFO + held reader fd → Append `oneshot` with nonempty body `"attacker bytes"`
  → `Err(CamelError::ProcessorError)` naming path and `"append"`, zero bytes
  read; command `cargo test -p camel-component-file --lib producer_append_fifo_with_reader`; expected RED (returns Ok pre-fix).
- `producer_done_file_fifo_with_reader_rejected_with_processor_error_unix`:
  regular body + FIFO marker + held reader fd → Override `oneshot` with
  nonempty body `"payload"` → `Err(CamelError::ProcessorError)` naming marker
  path and `"done"`, body file has body, zero marker bytes read;
  command `cargo test -p camel-component-file --lib producer_done_file_fifo_with_reader`; expected RED (returns Ok pre-fix).
- `producer_regular_append_and_done_file_still_work`: regular append file +
  prepopulated marker + absent marker → three writes → `"oldnew"`, body
  `"payload"` with truncated empty marker, body `"second"` with created empty
  `fresh-marker`; command
  `cargo test -p camel-component-file --lib producer_regular_append_and_done_file_still_work`;
  expected GREEN before and after (regression guard).
- `producer_fifo_probe_child`: env unset → immediate return; command
  `cargo test -p camel-component-file --lib producer_fifo_probe_child`;
  expected GREEN (no-op).

**Acceptance:**
- `cargo test -p camel-component-file --lib producer_fifo_probe_child` exits 0
  (no-op in full suite).
- The two `fifo_no_reader` tests fail with the 3 s parent timeout / blocked
  probe on the unmodified producer, and the two `fifo_with_reader` tests fail
  because the write returns `Ok`.
- `cargo fmt --check --all` exits 0.

- [x] 1.1

### Task 1.2: Add the producer regular-file open helper, switch Append + done-file opens, update CONTEXT.md

**Files:**
- `crates/components/camel-file/src/path_guard.rs` (modified)
- `crates/components/camel-file/src/lib.rs` (modified)
- `crates/components/camel-file/CONTEXT.md` (modified)

**Steps:**
1. In `src/path_guard.rs`, add
   `pub(crate) async fn open_regular_file_no_follow_nonblocking(opts: &tokio::fs::OpenOptions, path: &std::path::Path, operation: &str) -> Result<tokio::fs::File, CamelError>`
   (`opts` by reference — the builder chain yields `&mut OpenOptions`, which
   coerces to `&OpenOptions`, and `OpenOptions::open` takes `&self`; keep the
   temporary builder value alive across the await by passing the chain
   expression directly, as the existing calls do):
   open with `opts.open(path).await.map_err(CamelError::from)?`; then inside
   `#[cfg(unix)]` call `file.metadata().await.map_err(CamelError::from)?` and
   if `!meta.file_type().is_file()` return
   `Err(CamelError::ProcessorError(format!("cannot {operation} '{}': target is not a regular file", path.display())))`;
   on non-Unix keep the plain open (add `#[cfg(not(unix))] let _ = operation;`
   so no unused warning) and return the file. Document the flags, the fstat
   check, the ENXIO no-reader result, and the blocking-device limit in the
   doc comment.
2. In `src/lib.rs` import `open_options_no_follow_nonblocking` and
   `open_regular_file_no_follow_nonblocking` from `path_guard` (keep
   `open_options_no_follow` for the `Fail` branch, which stays unchanged).
3. Replace the Append open (`lib.rs:1267-1278`) with
   `tokio::time::timeout(config.write_timeout, open_regular_file_no_follow_nonblocking(open_options_no_follow_nonblocking().append(true).create(true), &target_path, "open file for append"))`
   keeping the `Timeout opening file for append` map_err and the existing
   `write_body_with_charset` / `flush` flow.
4. Replace the done-file open (`lib.rs:1335-1345`) with the same helper using
   `open_options_no_follow_nonblocking().write(true).create(true).truncate(true)`,
   `&done_path`, and operation `"create done file"`, keeping
   `Timeout creating done file` and the post-body ordering.
5. Update `crates/components/camel-file/CONTEXT.md`: in the `fileExist` bullet
   and the `doneFileName` bullet state that producer opens of existing paths
   (`Append`, done file) use `open_options_no_follow_nonblocking` +
   `ProcessorError` on a non-regular handle + ENXIO on a FIFO with no reader;
   note the device-open limit; in the Consumer section replace the sentence
   "The producer's flag set (`open_options_no_follow`) is unchanged" so it says
   only `Fail` and atomic-write `create_new` opens keep `open_options_no_follow`.
6. Run `cargo fmt --check --all` and
   `cargo clippy -p camel-component-file --all-targets -- -D warnings` and fix
   any issue.

**Tests:** (executable spec — name, arrange, act, assert)
- All six tests from Task 1.1 now pass:
  `cargo test -p camel-component-file --lib producer_` expected GREEN.
- `cargo test -p camel-component-file` (whole crate incl. `tests/`) expected
  GREEN.
- Non-Unix audit: grep the crate for `O_NONBLOCK`, `O_NOFOLLOW`, and
  `libc::` usage outside `#[cfg(unix)]`; every Unix-only call is inside
  `#[cfg(unix)]`. Discover installed targets from the active sysroot
  (`ls "$(rustc --print sysroot)/lib/rustlib"`; the Nix shell has no `rustup`
  and only a WASI non-Unix target, which tokio's `fs` feature does not support,
  so do not use it). If a supported non-Unix target such as
  `x86_64-pc-windows-msvc` is present, run
  `cargo check -p camel-component-file --target x86_64-pc-windows-msvc`;
  otherwise record the source audit in the task result.
- Modified consumer requirement (`Consumer active-file open confinement`,
  behavior preserved, stale producer clause dropped) stays covered by the
  existing `consumer_open_fifo_rejected_without_blocking_unix` and
  `consumer_open_symlink_leaf_fails_closed_unix` tests in the same crate run.

**Acceptance:**
- `cargo test -p camel-component-file` exits 0.
- `cargo clippy -p camel-component-file --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- `Fail` branch and `atomic_write.rs` are unchanged (`git diff --stat` shows
  only the listed files).
- No Unix-only API is called outside `#[cfg(unix)]`.

- [x] 1.2
