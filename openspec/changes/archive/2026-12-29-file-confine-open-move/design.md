# Design: file-confine-open-move

## Approach

### Probe record (verified on main 26a9028a7)

1. **Scan / skip.** `poll_logic.rs:807-812` (`scan_candidates::walk`) uses
   `fs::symlink_metadata`; a symlink entry has `file_type().is_file() ==
   false` and is never added as a candidate. Scan-time skip stays as is.
2. **Consumer open (#14).** `poll_logic.rs:319-321`:
   `fs::File::open(active_path)` inside the read-timeout block, then
   `f.metadata().await`. `tokio::fs::File::open` follows symlinks. A Unix
   FIFO opened read-only without `O_NONBLOCK` blocks inside the blocking
   open call; `tokio::time::timeout` returns but does not cancel that
   operation. The producer uses `open_options_no_follow()` (`path_guard.rs:
   59-65`, `O_NOFOLLOW` on Unix), `lib.rs:1241,1269,1337`; it is unused by
   the consumer. `active_path` comes from `FileReadLock::active_path`
   (`poll_logic.rs:109-114`): plain path, lock path, or `.camel-lock` rename
   target.
3. **Move target (#16).** `poll_logic.rs:478-547` (inside `poll_one_file`,
   guarded by `!noop && !delete && move_to.is_some()`):
   - `target_dir = base_path.join(move_dir)` (`:507`);
   - if the dir exists, `fs::canonicalize` it (`:508-521`); otherwise the
     fallback is the lexical `canonical_base.join(move_dir)` (`:523`);
   - containment is `resolved_target_dir.starts_with(&canonical_base)`
     (`:526`) — a lexical check on a nonexistent path;
   - `fs::create_dir_all(&target_dir)` (`:537`) follows a planted ancestor
     symlink (e.g. `base/moveto -> /outside`, `move_dir = "moveto/new"`);
   - the actual rename is in `finalize_locked_file` (`:153-174`), called at
     `:549`, using `base_path.join(move_dir).join(file_name)` with no further
     check.
   The URI `move` option deserializes into `move_to`
   (`lib.rs:760`) and is validated lexically at config time (`:812-826`).
4. **Producer precedent (`rc-0ks57`).** `lib.rs:1217,1234` calls
   `validate_path_is_within_base(dir_path, &target_path)` before and after
   `create_dir_all`. `path_guard.rs:75-171` rejects traversal, scans every
   cumulative component below the base with `symlink_metadata` (rejecting any
   symlink below the base, in-base or escaping), and requires the
   canonicalized nearest existing ancestor to start with the canonical base.
   The base itself may be a symlink; nonexistent base falls back to lexical
   traversal check.
5. **`preMove` / `moveFailed`.** Not present in this crate: only `move_to`
   exists. The move paths in the code are the two above; both are converted.
6. **Existing tests/spec.** `path_guard` producer tests at `lib.rs:4129-4220`
   cover producer symlink chains. Consumer tests in
   `tests/file_polling_consumer_tests.rs` cover read/delete/idempotent only;
   no consumer symlink test exists. Canonical
   `openspec/specs/file-component/spec.md` covers only producer confinement.

### Fix #14

In `path_guard.rs`, add a consumer open helper that sets
`O_NOFOLLOW | O_NONBLOCK` on Unix (do not change
`open_options_no_follow()` used by the producer). In `poll_logic.rs`, add a
`pub(crate)` open function (used by `poll_one_file` and unit tests) that
opens `active_path` with `.read(true)` through that helper and returns
`io::Result<(fs::File, Metadata)>`: after `f.metadata()` (fstat on the opened
descriptor), on Unix return
`io::Error::new(io::ErrorKind::InvalidInput, ...)` when
`!m.file_type().is_file()` (a symlink fails at open with ELOOP; a FIFO,
device, or directory is rejected by type; `O_NONBLOCK` keeps a writerless
FIFO open from blocking; device opens are not guaranteed nonblocking).
Failures flow through the existing `Ok(Err(e))` branch: warn, restore the
lock, `Ok(None)`. The scan-time skip and normal-file behavior stay identical.
Non-Unix keeps the existing plain open fallback (documented in
`path_guard.rs`).

### Fix #16

In the `poll_one_file` move block:
- Drop the `if target_dir.exists() { canonicalize } else { lexical }` branch
  and the `starts_with` check.
- Add a strict mode to the shared validator in `path_guard.rs`:
  `validate_path_is_within_base_strict(base, target)` canonicalizes the base
  once, fails with a confinement error if canonicalization fails (no lexical
  fallback), and runs the same symlink-chain and nearest-existing-ancestor
  checks against that canonical base. `validate_path_is_within_base` keeps its
  existing producer behavior unchanged.
- Define `validate_move_target(base, target)` that runs inside
  `tokio::task::spawn_blocking` (the checks use synchronous `std::fs` calls)
  and calls `validate_path_is_within_base_strict`. A `JoinError` maps to
  `CamelError::ProcessorError`. Both validation passes use this helper, so the
  base must canonicalize successfully at both passes and the checks use the
  canonicalized base result.
- Call `validate_move_target(base_path, &target_dir)` before
  `fs::create_dir_all(&target_dir)`. On error, warn, attempt lock restoration
  (rename-lock rename back or in-process lock removal; best effort — the warn
  path does not promise restoration succeeded), return `Ok(None)`.
- `create_dir_all(&target_dir)` as today.
- Call `validate_move_target(base_path, &target_dir)` again after creation,
  mirroring `lib.rs:1234`; on error restore lock and return `Ok(None)`
  without renaming.
- To make post-validation testable deterministically, add a `#[cfg(test)]`
  hook invoked between `create_dir_all` and the post-validation call
  (`#[cfg(test)] pub(crate) static POST_CREATE_TEST_HOOK: Mutex<Option<
  PostCreateTestHook>>` with a named `PostCreateTestHook` struct holding
  `fixture: PathBuf` and `callback: Box<dyn Fn(&Path) + Send + Sync>`: on a
  fixture-path match the whole hook is taken out of the outer `Option` before
  the lock is released and invoked outside the lock — one-shot, so a fixture
  panic cannot poison the lock — and a non-matching path is a no-op). It is compiled out
  in non-test builds; a unit test installs a callback guarded by path equality
  (with a drop guard that clears it) to replace the freshly created target
  directory with a symlink to an outside directory and asserts the
  post-validation rejection path (no rename, no exchange, lock released).
- `finalize_locked_file` renames into the validated `target_dir` chain. Pass
  the validated target file path (`target_dir.join(&file_name)`) to
  `finalize_locked_file` so the rename cannot drift from the checked path.
  Both lock variants use it.

Scope of the guarantee: the check covers the target directory chain below the
configured base (`base_path.join(move_dir)`), not the destination basename;
the rename replaces a destination leaf rather than following it. Symlinks
present at pre-validation (in any component below the base, in-base or
escaping) are rejected before any directory is created and are never
followed by the rename. Any symlink present or planted after pre-validation —
including before `create_dir_all` starts, during creation, or after
re-validation — remains the documented concurrent-race residual (same as
producer, CONTEXT.md): post-validation failure means no rename and no
exchange, but directories created during the race may remain. The base
itself may be a symlink (canonicalized normally).

## Affected crates

- `camel-component-file`: `src/poll_logic.rs`, `src/path_guard.rs` (new
  consumer open helper + strict validator mode), `src/lib.rs` (unit tests),
  `Cargo.toml` (dev-dependency tokio `process` feature for the FIFO probe),
  `tests/file_polling_consumer_tests.rs` (existing test stays green),
  `CONTEXT.md`.

## Architecture boundaries

Component-internal confinement only; no Runtime/DSL/API change. Reuses
existing `path_guard` helpers. Produces no public API change.

## Alternatives considered

- **`openat2`/fd-relative IO:** rejected for this change; that is ruling item
  9 (P3 design decision) and would change both producer and consumer.
- **Canonicalizing after `create_dir_all` only:** rejected because the
  ancestor symlink is followed during creation; pre-validation plus
  post-validation matches the producer pattern.
- **Keeping the lexical fallback with a post-create check:** rejected; a
  lexical path is not evidence of containment, and the producer's helper
  already handles nonexistent targets via the nearest existing ancestor.
