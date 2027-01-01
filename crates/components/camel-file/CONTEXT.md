# camel-file

File system component for rust-camel. Polls directories for new or changed files (consumer)
and writes exchange bodies to disk (producer).

## File Producer: Atomic Write Contract Surface

The producer's `Override` and `TryRename` write strategies route through a single
private helper: `crate::atomic_write::atomic_write`. The contract surface below governs
what the producer accepts, what it rejects, and what behavior is forbidden to be silent.

Spec reference: `docs/superpowers/specs/2026-06-20-rc-o6o-framework-contract-bugs.md` §3.3, §4.1.

### Accepted names / values

- **`fileName` URI param** and **`CamelFileName` exchange header**: arbitrary non-empty
  RELATIVE strings. Nested paths (`a/b/c.bin`) are accepted; the producer creates parent
  directories via `create_dir_all(target_path.parent())` before writing. Confinement is
  enforced in two layers: `validate_relative_filename` (lexical pre-check: rejects
  absolute paths, `..` components, NUL bytes — runs BEFORE any filesystem touch, since an
  absolute value would otherwise discard the base on `Path::join`) and
  `validate_path_is_within_base` (canonicalize-based base containment). Both in `src/path_guard.rs`.
- **`fileExist` URI param**: `Override` (default), `Append`, `Fail`, `Ignore`, `TryRename`.
  Unknown values raise `CamelError::InvalidUri` at config time. On Unix, the `Fail`
  open uses `O_NOFOLLOW` (`open_options_no_follow`, `src/path_guard.rs`), while the
  producer opens of existing paths (`Append`, done file) use
  `open_options_no_follow_nonblocking` (`O_NOFOLLOW | O_NONBLOCK`) plus a
  regular-file `fstat` check on the opened handle:
  a SYMLINK LEAF fails the open, closing the check/open race for the final path
  component. A non-regular target (FIFO with a reader, device, directory) is
  rejected with `CamelError::ProcessorError` naming the path and the operation,
  and a FIFO with no reader fails promptly with `ENXIO` (`CamelError::Io`).
  Device opens are not guaranteed to be nonblocking under `O_NONBLOCK`; such a
  device can hold a blocking-pool thread until the open returns, and the handle
  check rejects it only afterward (documented limit). Any symlinked component
  below the configured base is rejected at validation time — leaf or
  intermediate, in-base or escaping — via a cumulative `symlink_metadata` chain
  scan; containment is verified against the nearest existing ancestor
  (canonicalized), and `FileProducer::call` re-verifies
  containment after `autoCreate`-created directories, before the first open or
  rename. The deterministic symlinked-ancestor escape is closed; the documented
  residual is now a concurrently planted symlink between validation and
  mkdir/open (post-create re-verification blocks the write but cannot undo
  directories created during the race). The base itself may be a symlink
  (canonicalized normally).
  See ADR-0109 for the accepted-residual record.
- **`tempPrefix` URI param**: a plain filename prefix (no path separators, no absolute paths,
  no null bytes). Validated by `is_valid_temp_prefix` (`src/path_guard.rs`). Required when
  `fileExist=TryRename`. The generated temp name carries an additional unpredictable
  64-bit random infix (`prefix + hex + "." + file_name`), so a local attacker cannot
  pre-create the predicted path to force write failures.
- **`durable` URI param**: boolean, default `false`. When `true`, the producer fsyncs the
  temp file and the parent directory after the atomic rename, in the order
  (temp → rename → parent dir). Crash-safe but slower. Errors propagate (caller opted into strict durability); users who want lenient behavior leave `durable=false`.
- **Test-environment precondition (rc-3680l)**: the two `durable=true` lib tests
  (`atomic_write_durable_true_succeeds_and_persists_content`,
  `atomic_write_durable_still_persists_content_after_the_migration`) skip with a printed
  named reason when their tempdir is on ntfs3 (`statfs` magic `0x7366746e`, e.g.
  `TMPDIR=/home/shared/tmp`): kernel ntfs3 can return spurious `EINVAL` from fsync on
  healthy files (unlocked `ni_write_parents` race, D5) and stall writes 45 s+ (D1 family),
  tripping the configured write_timeout wrappers — neither defect was observed on
  ext4/tmpfs during the rc-3680l probe. Point `TMPDIR` at a POSIX-local filesystem
  (ext4/tmpfs) to execute the full assertions. This precondition is test-side only; the
  production durability contract above is unchanged.
- **`doneFileName` URI param**: done-marker filename pattern with `${file:name}`
  substitution. The substituted name passes through the SAME confinement as the body
  write (`validate_relative_filename` + `validate_path_is_within_base`) and is opened
  with `open_options_no_follow_nonblocking` (`O_NOFOLLOW | O_NONBLOCK`) plus the
  regular-file `fstat` check: a non-regular marker target is rejected with
  `CamelError::ProcessorError` naming the marker path and the operation, and a FIFO
  marker with no reader fails promptly with `ENXIO` (`CamelError::Io`) — a
  header-controlled `CamelFileName` cannot smuggle an absolute path or `..` into the
  done-file side path. Device marker opens are subject to the same blocking-open limit
  as the `Append` open (see the `fileExist` bullet).
- **`maxWriteBytes` URI param**: u64, default `0` (unlimited). When > 0, the producer
  rejects bodies larger than the cap (text bodies pre-checked; stream bodies copied
  through a `take(max+1)` and error when the copied count exceeds the cap).

### Rejected names / values (strict, per ADR-0016)

- **`fileName` that is absolute, contains `..`, or contains NUL**: rejected by
  `validate_relative_filename` (lexical pre-check) — the error message names the
  parameter (`fileName` / `doneFileName`).
- **`tempPrefix` containing path separators (`/`, `\`) or null bytes**: rejected at config
  time by `FileConfig::validate` (`src/lib.rs`).
- **`tempPrefix` that is an absolute path**: rejected at config time.
- **`fileExist=TryRename` without `tempPrefix`**: rejected at config time by
  `FileConfig::validate` (`src/lib.rs`).
- **`durable=maybe` (or any non-boolean)**: rejected with `CamelError::InvalidUri` by
  `parse_bool_param`.
- **Symlink leafs on producer opens (Unix)**: `Fail` opens keep the
  `open_options_no_follow` helper (`O_NOFOLLOW`), and the `Append` and done-file
  opens use `open_options_no_follow_nonblocking` (`O_NOFOLLOW | O_NONBLOCK`) plus
  the regular-file handle check; a symlink FINAL component fails the open with
  `ELOOP`. The atomic-write temp open keeps inline `create_new` + `O_NOFOLLOW` in
  `atomic_write.rs` (same flags, not the `open_options_no_follow` helper). Any
  symlinked component below the configured base is rejected at validation time —
  leaf or intermediate, in-base or escaping; the residual is narrowed to a
  concurrently planted symlink between validation and mkdir/open (see Accepted
  names / values).
- **Body larger than `maxWriteBytes`** (when > 0): rejected with
  `CamelError::ProcessorError` naming the limit.
- **Cross-filesystem rename (EXDEV)**: if the OS rejects the rename with EXDEV (errno 18),
  the producer returns `CamelError::ProcessorError("cross-filesystem rename rejected ...")`.
  The producer does NOT silently fall back to a non-atomic copy.

### Forbidden silent behavior

- The temp file MUST live at `target_path.parent().join(temp_prefix + random_infix + "." + target_path.file_name())`.
  Concatenating the prefix with the full nested `fileName` (the Bug C root cause) is forbidden.
  Dropping the random infix (making the temp name predictable again) is forbidden.
- On write or rename failure, the temp file MUST be removed by the `TempFileGuard` RAII guard.
  A stray temp file after a failed write is a bug.
- `durable=true` MUST fsync in the order: temp file → rename → parent directory. Fsyncing the
  parent directory BEFORE the rename does NOT persist the new name and is forbidden.
- The done-file write MUST NOT skip `validate_relative_filename` /
  `validate_path_is_within_base` — the substituted `${file:name}` derives from the
  header-influenced `file_name`, so it is exchange-data-influenced and needs the full
  confinement of the body write.

## File Consumer: Confinement Contract

Spec reference: `openspec/changes/file-confine-open-move/specs/file-component/spec.md`.

### Active-file open

- The consumer opens the active file with `open_options_no_follow_nonblocking`
  (`src/path_guard.rs`). On Unix the flags are `O_NOFOLLOW | O_NONBLOCK`. Among
  producer opens, only `Fail` keeps the `open_options_no_follow` helper; the
  atomic-write temp open keeps inline `create_new` + `O_NOFOLLOW` in
  `atomic_write.rs` (same flags, not the helper); and the `Append` and done-file
  opens use the same nonblocking no-follow flag set plus a regular-file handle
  check (File Producer contract surface above).
- If the open succeeds, `open_consumer_active_file` (`src/poll_logic.rs`) checks the
  opened handle's metadata: on Unix any non-regular handle is rejected before any read.
  A symlink leaf fails at open with `ELOOP`. A socket may fail at open before the metadata
  check. Open errors also fail closed: the file is not delivered.
- `O_NONBLOCK` only prevents a writerless FIFO open from blocking. Device opens are not
  guaranteed to be nonblocking under `O_NONBLOCK`; the handle type check rejects them.
- On failure the file is not delivered, the read lock is released (an in-process lock is
  removed; a renamed lock file is renamed back — restoration is attempted, not
  guaranteed), and the poll continues.
- The scan-time symlink skip and the behavior for normal regular files are unchanged.
- On non-Unix platforms the plain open fallback remains.

### Move target

- The consumer's move target is configured with the `move` URI option (`move_to` field).
  `preMove` and `moveFailed` do not exist in this crate; only `move` (`move_to`) exists.
- `validate_move_target` (`src/poll_logic.rs`) runs
  `validate_path_is_within_base_strict` (`src/path_guard.rs`) in `spawn_blocking` before
  `create_dir_all` and again after it, before the rename. The strict validator requires
  successful base canonicalization and uses the canonicalized result; there is no lexical
  fallback.
- A symlink component below the configured base that is present at pre-validation, or a
  nearest existing ancestor that canonicalizes outside the canonicalized base, rejects
  the move before any directory is created. That pre-validation rejection skips the
  destination rename, produces no exchange, creates no directory or file outside the
  base, and runs the rejection cleanup. Restoring the original pathname of a renamed
  lock is attempted, not guaranteed.
- A post-validation rejection (after `create_dir_all`) prevents the rename and exchange
  delivery but does not roll back directory creation; directories created before or
  during the race may remain.
- A final rename failure after validation is distinct from target rejection: it only logs
  an error, and the rejection cleanup does not run. Do not assume the file is back at its
  original pathname.
- The base itself may be a symlink (canonicalized normally). If the base cannot be
  canonicalized, the move fails closed.
- A rejected move releases any idempotency key inserted by that attempt, removes an
  in-process lock, and attempts to rename a renamed lock file back to its original path
  (best effort).
- The check covers the target directory chain (`base/move/...`), not the destination
  basename; the rename replaces a destination leaf rather than following it. A move into
  a symlink-free target inside the base succeeds, including target directories that do
  not yet exist.
- Residual: a symlink that is present or planted at any point after pre-validation —
  including before `create_dir_all` starts, during directory creation, or after
  post-validation — is the documented concurrent-race residual. If post-validation fails,
  there is no rename and no exchange, but directories created during the race may remain.
  Rejection clears the in-process lock or attempts rename-lock restoration (best effort).

## Language

**FileConfig**: URI-deserialized configuration for `file:` endpoints. Holds directory path,
polling delays, write strategy, temp-file prefix, durable flag, charset, and recursive-scan
options. `FileConfig::validate` (`src/lib.rs`) validates it at construction. Invalid
configurations surface as `CamelError::Config` or `CamelError::InvalidUri` before any
exchange is processed.
_Avoid_: file options, file settings (use FileConfig when referring to the parsed struct).

**FileProducer**: Tower `Service<Exchange>` that writes the exchange body to disk under
`directory` + `fileName` (resolved from the `CamelFileName` header or `fileName` URI param).
Uses the `atomic_write` helper for `Override` and `TryRename` strategies. The `Fail` strategy uses `OpenOptions::create_new(true)` directly (the OS-level create is already atomic — no temp file or rename needed for `Fail`).
_Avoid_: file writer, file sink.

**atomic_write (pub(crate))**: The private helper at `src/atomic_write.rs` that performs
temp-file-then-rename atomically. Not exported outside the crate (YAGNI — one consumer).
If a second component needs it later, extract into a shared crate then.
_Avoid_: file writer utility, fs helper (too generic).

## Log-level policy

Per ADR-0012.

**Outside-contract metric:**
- `b-prime:file:poll-send` (`fn poll_directory`, `src/poll_logic.rs:613`): a
  poll candidate's `context.send(exchange)` failed (route channel closed). The
  poll loop increments the metric and returns `Err(CamelError::ChannelClosed)`;
  the consumer's poll loop logs `warn!` and continues (nothing reaches
  supervision) — the metric is the operator signal.
