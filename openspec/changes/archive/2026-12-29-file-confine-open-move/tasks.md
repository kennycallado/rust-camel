# Tasks: file-confine-open-move

## camel-component-file

### Task 1.1: Consumer active-file open uses no-follow/nonblocking helper and regular-file check

**Files:**
- `crates/components/camel-file/Cargo.toml` (modified — dev-dependency tokio feature `process`)
- `crates/components/camel-file/src/path_guard.rs` (modified)
- `crates/components/camel-file/src/poll_logic.rs` (modified)
- `crates/components/camel-file/src/lib.rs` (modified — unit tests)

**Steps:**
1. **Red first (behavioral, compiles against current code).** In the `#[cfg(test)] mod tests` of `src/lib.rs` (near `test_poll_one_file_sets_all_headers`, which already imports `poll_one_file`), add the `#[cfg(unix)] #[tokio::test]` `consumer_open_symlink_leaf_fails_closed_unix` described below using ONLY `poll_one_file` and existing `FileConfig`/tempdir helpers (no new symbols). Run it: it fails on current code because `fs::File::open` follows the symlink and returns `Ok(Some(exchange))` instead of `Ok(None)`.
2. In `path_guard.rs`, add `pub(crate) fn open_options_no_follow_nonblocking() -> tokio::fs::OpenOptions` next to `open_options_no_follow` (do NOT change the existing producer helper): on `#[cfg(unix)]` set `opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)`; on non-Unix set no custom flags. Doc comment: consumer-only open options; `O_NONBLOCK` prevents a FIFO open waiting for a writer; device opens are not guaranteed nonblocking; producer flag set unchanged.
3. In `poll_logic.rs`, add `pub(crate) async fn open_consumer_active_file(path: &Path) -> std::io::Result<(fs::File, std::fs::Metadata)>`: open `path` with `crate::path_guard::open_options_no_follow_nonblocking().read(true)`; await `f.metadata()`; on `#[cfg(unix)]`, if `!m.file_type().is_file()` return `Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("not a regular file: {}", path.display())))`; otherwise return `Ok((f, m))`.
4. In `poll_one_file`, replace the read-timeout closure body at `poll_logic.rs:319-323` (`fs::File::open(active_path)` + `f.metadata()`) with `open_consumer_active_file(active_path).await`. Keep the existing timeout wrapper, the `Ok(Err(e))` warn + lock-restore (rename `.camel-lock` back / remove in-process lock) + `Ok(None)`, and the `Ok(Ok((f, m)))` arm unchanged.
5. Add the FIFO probe test `consumer_open_fifo_rejected_without_blocking_unix` in `src/lib.rs` mod tests: a child-process probe via `tokio::process` as specified below. Add `"process"` to the `tokio` features in `[dev-dependencies]` of `crates/components/camel-file/Cargo.toml` (tests only; do not change the normal dependency's features). In the same test file block add the direct helper assertion inside the child process.
6. Run the two tests; then run the full crate tests.

**Tests:** (executable spec — Red first: `consumer_open_symlink_leaf_fails_closed_unix` must be written and run before steps 2-4 and must fail as described; after the implementation both tests pass)
- `consumer_open_symlink_leaf_fails_closed_unix` (in `src/lib.rs`, `#[cfg(unix)] #[tokio::test]`):
  - setup: tempdirs `base` and `outside`; write `outside/secret.txt` = `b"secret"`; `std::os::unix::fs::symlink(outside.path().join("secret.txt"), base.path().join("link.txt"))`.
  - action: build `FileConfig::from_uri(&format!("file:{}?noop=true&readLock=Rename", base.display()))`; call `poll_one_file` on `base/link.txt` with empty filters/seen/locks/idempotent repo.
  - assert: result `Ok(None)` (red on current code: returns `Ok(Some(exchange))`); `base/link.txt` exists again via `std::fs::symlink_metadata(&base.join("link.txt")).is_ok()` (rename lock restored to original path); `!base.join("link.txt.camel-lock").exists()`.
  - command: `cargo test -p camel-component-file --lib consumer_open_symlink_leaf_fails_closed_unix`
  - expected: fail before implementation, pass after.
- `consumer_open_fifo_rejected_without_blocking_unix` (in `src/lib.rs`, `#[cfg(unix)] #[tokio::test]`):
  - setup: tempdir `base`; create writerless FIFO at `base/pipe` via `libc::mkfifo` (`CString::new(pipe.as_os_str().as_encoded_bytes())`, mode `0o600`); assert `symlink_metadata(&pipe).unwrap().file_type().is_fifo()`.
  - action: use the repo's existing killable-probe pattern (`tests/jms_crash_probe_cases.rs:124-134`): `tokio::process::Command::new(std::env::current_exe())` with args `["--exact", "tests::fifo_probe_child", "--nocapture", "--test-threads=1"]`, env `CAMEL_FILE_FIFO_PROBE_DIR` set to the tempdir path, `stdout(Stdio::piped())`, `.kill_on_drop(true)`, and await `tokio::time::timeout(Duration::from_secs(3), cmd.output())`. The child test `fifo_probe_child` returns immediately unless that env is set, and when set derives `base = PathBuf::from(env_var)` and `fifo = base.join("pipe")`, calls `open_consumer_active_file(&fifo)` asserting `Err` with `kind() == std::io::ErrorKind::InvalidInput` (not `TimedOut`), then runs `poll_one_file` with `FileConfig::from_uri(&format!("file:{}?readTimeout=5000", base.display()))` inside `tokio::time::timeout(Duration::from_secs(2), future)` asserting `Ok(Ok(None))`, then prints the completion marker `FIFO_PROBE_OK` to stdout. `output()` drains the pipes concurrently; on timeout the future is dropped and `kill_on_drop` kills the child (no PID reuse window, no external `timeout` executable).
  - assert: the `timeout` result is `Ok` (else panic "FIFO probe blocked"); `output.status.success()`; `String::from_utf8_lossy(&output.stdout)` contains `FIFO_PROBE_OK` (proves the exact probe ran to completion); the child's `InvalidInput` assertion proves type rejection distinct from timeout; removing `O_NONBLOCK` makes the child hang, timeout drops and kills it, and the test fails.
  - assert: child exits 0 within 3 s; its `InvalidInput` assertion proves type rejection distinct from timeout; a regression removing `O_NONBLOCK` makes the child hang and be killed, failing the test instead of hanging the suite.
  - command: `cargo test -p camel-component-file --lib consumer_open_fifo_rejected_without_blocking_unix`
  - expected: before step 3 the test does not compile (`open_consumer_active_file` absent); with a helper lacking `O_NONBLOCK` the child is killed and the test fails; with the implementation it passes.
- Existing `polling_consumer_reads_file_into_body` (in `tests/file_polling_consumer_tests.rs`) must stay green: normal regular file read returns the file content.

**Acceptance:**
- Commands run separately, each exits 0:
  `cargo test -p camel-component-file --lib consumer_open_symlink_leaf_fails_closed_unix`
  and
  `cargo test -p camel-component-file --lib consumer_open_fifo_rejected_without_blocking_unix`.
- `cargo test -p camel-component-file` exits 0 (existing tests stay green).
- `cargo clippy -p camel-component-file --all-targets -- -D warnings` exits 0.
- `open_options_no_follow()` (producer helper) itself is unchanged (its body and producer callers are untouched; producer confinement tests stay green). Task 1.2 later refactors the validator in the same file.

- [x] 1.1

### Task 1.2: Consumer move-target containment via validate_path_is_within_base pre/post create_dir_all

**Files:**
- `crates/components/camel-file/src/path_guard.rs` (modified — strict validator mode)
- `crates/components/camel-file/src/poll_logic.rs` (modified)
- `crates/components/camel-file/src/lib.rs` (modified — unit tests)

**Steps:**
1. **Red first.** In `src/lib.rs` mod tests add `consumer_move_rejects_planted_ancestor_symlink_unix` (specified below) and run it: fails on current code because the lexical fallback accepts the move and `create_dir_all` creates `outside/new`, returning a rename into the symlink target (or at minimum creating `outside/new`).
2. In `poll_one_file` (`poll_logic.rs:478-547`), keep the `Path::new(move_dir).is_absolute()` guard; remove the `if target_dir.exists() { canonicalize } else { canonical_base.join(move_dir) }` branch, the `resolved_target_dir.starts_with(&canonical_base)` check, and the now-unused `let canonical_base = match fs::canonicalize(base_path).await` block.
3. In `path_guard.rs`, add `pub(crate) fn validate_path_is_within_base_strict(base_dir: &std::path::Path, target_path: &std::path::Path) -> Result<(), CamelError>`: canonicalize `base_dir` once and return `CamelError::ProcessorError(format!("Cannot canonicalize base directory: {e}"))` on failure (no lexical fallback), then run the same traversal + cumulative `symlink_metadata` chain scan + nearest-existing-ancestor containment against that canonical base. Refactor the existing body into a shared private `validate_with_canonical_base(base_dir, canonical_base, target_path)` helper; `validate_path_is_within_base` keeps its current `if base_dir.exists()` / lexical-fallback behavior unchanged for the producer.
4. Add `async fn validate_move_target(base: &Path, target: &Path) -> Result<(), CamelError>` in `poll_logic.rs`: inside `tokio::task::spawn_blocking` (clone `PathBuf`s), call `crate::path_guard::validate_path_is_within_base_strict(base, target)`; map a `JoinError` to `CamelError::ProcessorError`.
5. Call `validate_move_target(base_path, &target_dir)` before `fs::create_dir_all(&target_dir)`. On `Err(e)`: `warn!(dir = %target_dir.display(), error = %e, "Rejecting move_to outside base directory")`, restore lock (existing rename-back / in-process remove blocks), return `Ok(None)`.
6. Keep `fs::create_dir_all(&target_dir).await` and its existing error branch. Immediately after it, under `#[cfg(test)]` run the post-create test hook (`POST_CREATE_TEST_HOOK`, see step 8), then call `validate_move_target(base_path, &target_dir)` again; on `Err(e)`: same warn + lock-restore + `Ok(None)` (no rename happens).
7. Compute `let mut move_target_path: Option<PathBuf> = None;` before the move block; after post-validation set `move_target_path = Some(target_dir.join(&file_name));`. Change `finalize_locked_file` signature to `(config: &crate::FileConfig, lock: &FileReadLock, move_target: Option<&Path>)`: in both `None|InProcess` and `Rename` branches, delete uses `remove_file` as today, and the move branch uses `if let Some(target_path) = move_target { fs::rename(source, target_path).await }` (warn on Err as today) instead of recomputing `base_path.join(move_dir).join(file_name)`. Call site: `finalize_locked_file(config, &lock, move_target_path.as_deref()).await;`.
8. Add the `#[cfg(test)]` hook in `poll_logic.rs` using a named struct to keep Clippy `type_complexity` clean: `pub(crate) struct PostCreateTestHook { pub fixture: PathBuf, pub callback: Box<dyn Fn(&Path) + Send + Sync> }` and `pub(crate) static POST_CREATE_TEST_HOOK: std::sync::Mutex<Option<PostCreateTestHook>> = std::sync::Mutex::new(None);`. `#[cfg(test)] fn run_post_create_test_hook(target_dir: &Path)` locks the mutex, checks the stored `fixture` equals `target_dir` exactly and if so takes the whole hook out of the outer `Option` (`guard.take()`), drops the lock, then invokes `(hook.callback)(target_dir)` outside the lock (one-shot; a fixture panic cannot poison the mutex; non-matching paths are a no-op). Called only under `#[cfg(test)]` between `create_dir_all` and post-validation.
9. Add the six unit tests below in `src/lib.rs` mod tests using `crate::poll_logic` items already imported plus `PostCreateTestHook`/`POST_CREATE_TEST_HOOK`; install the hook with the fixture path and clear it with a drop guard (even on failure).

**Tests:** (executable spec — `consumer_move_rejects_planted_ancestor_symlink_unix` is written and must fail before steps 2-6; the other tests are regression/proof tests for the new branches)
- `consumer_move_rejects_planted_ancestor_symlink_unix` (in `src/lib.rs`, `#[cfg(unix)] #[tokio::test]`):
  - setup: tempdirs `base`, `outside`; `fs::write(base.join("in.txt"), b"payload")`; `symlink(outside.path(), base.join("moveto"))`; config `file:{base}?move=moveto/new`.
  - action: call `poll_one_file` on `base/in.txt`.
  - assert: result `Ok(None)`; `base/in.txt` exists with content `b"payload"`; `!outside.path().join("new").exists()`; `base.join("moveto/new").exists()` is false (`exists()` follows the link).
  - command: `cargo test -p camel-component-file --lib consumer_move_rejects_planted_ancestor_symlink_unix`
  - expected: fail before implementation (`outside/new` created or exchange produced), pass after.
- `consumer_move_rejection_attempts_rename_lock_restore_unix` (in `src/lib.rs`, `#[cfg(unix)] #[tokio::test]`):
  - setup: same planted symlink; config `file:{base}?move=moveto/new&readLock=Rename`.
  - action: call `poll_one_file` on `base/in.txt`.
  - assert: result `Ok(None)`; `base/in.txt` exists with content `b"payload"` (lock restored); `!base.join("in.txt.camel-lock").exists()`; `!outside.path().join("new").exists()`.
  - command: `cargo test -p camel-component-file --lib consumer_move_rejection_attempts_rename_lock_restore_unix`
  - expected: fail before implementation, pass after.
- `consumer_move_to_nested_nonexistent_dir_succeeds` (in `src/lib.rs`, `#[tokio::test]`):
  - setup: tempdir `base`; `fs::write(base.join("in.txt"), b"payload")`; config `file:{base}?move=a/b`.
  - action: call `poll_one_file` on `base/in.txt`.
  - assert: result `Ok(Some(_))`; `base/a/b/in.txt` exists with content `b"payload"`; `!base/in.txt.exists()`.
  - command: `cargo test -p camel-component-file --lib consumer_move_to_nested_nonexistent_dir_succeeds`
  - expected: pass before and after (regression guard for normal moves).
- `consumer_move_to_nested_dir_succeeds_with_symlinked_base` (in `src/lib.rs`, `#[cfg(unix)] #[tokio::test]`):
  - setup: tempdir `parent`; `std::fs::create_dir(parent.path().join("real"))`; `symlink(parent.path().join("real"), parent.path().join("base"))`; write `parent/base/in.txt` = `b"payload"`; config `file:{parent/base}?move=a/b`.
  - action: call `poll_one_file` on `parent/base/in.txt`.
  - assert: result `Ok(Some(_))`; `parent/real/a/b/in.txt` exists with content `b"payload"`; `!parent/base/in.txt.exists()`.
  - command: `cargo test -p camel-component-file --lib consumer_move_to_nested_dir_succeeds_with_symlinked_base`
  - expected: pass before and after (symlinked base supported).
- `strict_validator_rejects_missing_base_while_producer_accepts` (in `src/lib.rs`, `#[test]`):
  - setup: tempdir `parent`; `base = parent.path().join("missing")` (does not exist); `target = base.join("a").join("b.txt")`.
  - action: call `crate::path_guard::validate_path_is_within_base(&base, &target)` and `crate::path_guard::validate_path_is_within_base_strict(&base, &target)`.
  - assert: producer validator returns `Ok(())` (existing lexical-fallback behavior for auto-create); strict validator returns `Err` whose message contains "Cannot canonicalize base directory".
  - command: `cargo test -p camel-component-file --lib strict_validator_rejects_missing_base_while_producer_accepts`
  - expected: pass after implementation (fails if strict mode silently delegates to the lexical fallback).
- `consumer_move_post_validation_failure_leaves_no_rename_unix` (in `src/lib.rs`, `#[cfg(unix)] #[tokio::test]`):
  - setup: tempdirs `base`, `outside`; `fs::write(base.join("in.txt"), b"payload")`; config `file:{base}?move=moveto/new&readLock=InProcess`; install `POST_CREATE_TEST_HOOK` keyed to the exact fixture path `base/moveto/new` with a closure that removes `base/moveto/new` (`std::fs::remove_dir_all(target_dir)`) and creates `symlink(outside.path(), target_dir)`; use a drop guard to reset the hook to `None` when the test exits.
  - action: call `poll_one_file` on `base/in.txt` (in-process lock is acquired before open; hook fires after `create_dir_all`; post-validation sees the symlink and rejects).
  - assert: result `Ok(None)`; `base/in.txt` exists with content `b"payload"`; `!outside.path().join("in.txt").exists()` (no rename into outside); `in_process_locks.is_empty()` (lock released).
  - command: `cargo test -p camel-component-file --lib consumer_move_post_validation_failure_leaves_no_rename_unix`
  - expected: pass after implementation; fails if the post-create re-validation is removed (exchange produced and file renamed into `outside`).

**Acceptance:**
- Each task test passes individually (six separate `cargo test -p camel-component-file --lib` invocations, one per test name, each exit 0).
- `cargo test -p camel-component-file` exits 0.
- `cargo clippy -p camel-component-file --all-targets -- -D warnings` exits 0.
- `grep -n "canonical_base.join(move_dir)" crates/components/camel-file/src/poll_logic.rs` finds no match.
- `finalize_locked_file` no longer computes `base_path.join(move_dir)`.
- `POST_CREATE_TEST_HOOK` is behind `#[cfg(test)]` (not present in non-test builds) and path-keyed.
- `validate_path_is_within_base` keeps its existing producer behavior (existing `validator_*` and producer confinement tests stay green); `validate_path_is_within_base_strict` is used by the consumer.

- [x] 1.2

### Task 1.3: Document consumer confinement contract in camel-file CONTEXT.md

**Files:**
- `crates/components/camel-file/CONTEXT.md` (modified)

**Steps:**
1. Add a new `## File Consumer: Confinement Contract` section (after the producer section, before `## Language`) with:
   - Active-file open: `open_options_no_follow_nonblocking` (Unix `O_NOFOLLOW | O_NONBLOCK`) plus handle metadata regular-file check; symlink leaf fails at open (ELOOP), FIFO/device/directory rejected by type (`O_NONBLOCK` only prevents FIFO open blocking; device opens are not guaranteed nonblocking); scan-time symlink skip unchanged; non-Unix plain open fallback.
   - Move target (`move` option / `move_to`): `validate_move_target` (`validate_path_is_within_base_strict`: base canonicalization required and its result used, no lexical fallback) run in `spawn_blocking` before `create_dir_all` and re-run after it; symlinks below the base present at pre-validation are rejected before any directory is created and the file stays put; base may be symlink; base canonicalization failure fails closed.
   - Residual wording: a symlink present or planted after pre-validation (including before `create_dir_all` starts, during creation, or after re-validation) is the documented concurrent-race residual; post-validation failure means no rename/exchange but race-created directories may remain; rejection clears the in-process lock or attempts rename-lock restore (best effort).
   - Note `preMove`/`moveFailed` do not exist in this crate; only `move` (`move_to`).
2. Verify the section matches the blessed spec wording.

**Tests:** (documentation task — no new test; verify via documentation checks)
- `rg -n "preMove|moveFailed" crates/components/camel-file/CONTEXT.md` → only the explicit "do not exist in this crate" note matches.
- `cargo test -p camel-component-file` exits 0 (no accidental code impact).
- `cargo fmt --check --all` exits 0.

**Acceptance:**
- CONTEXT.md contains the consumer open/move confinement contract and residual wording.
- `openspec validate file-confine-open-move --type change --strict --json` exits 0.
- `cargo test -p camel-component-file` and `cargo clippy -p camel-component-file --all-targets -- -D warnings` exit 0.

- [x] 1.3
