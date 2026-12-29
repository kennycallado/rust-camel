# Proposal: file-confine-open-move

## Why

Two GitHub AI Scan alerts (2026-12-28) in `camel-component-file`, ruled
confirmed by e_opus (ruling EOPUS-GH-AI-SCAN-2026-12-28, item 5):

- **#14 (medium, CWE-367 / TOCTOU):** `poll_logic.rs` opens the consumer's
  active file with `fs::File::open`, which follows symlinks. The scanner skips
  symlinks only at scan time, so a writer in the polled directory can swap a
  file for a symlink between scan and open.
- **#16 (high, CWE-59):** the consumer move-target check falls back to the
  lexical path `canonical_base.join(move_dir)` when the target directory does
  not exist. `create_dir_all` then follows a planted ancestor symlink outside
  the base. This is the deterministic defect that `rc-0ks57` fixed in the
  producer but not in the consumer.

## What Changes

- Consumer active-file open uses the no-follow helper with Unix
  `O_NOFOLLOW | O_NONBLOCK` (new consumer helper; producer flags unchanged),
  runs the metadata check on the opened handle, and rejects a symlink leaf or
  any non-regular file before reading. Normal files and scan-time behavior are
  unchanged.
- Consumer move-target validation uses the producer's
  `validate_path_is_within_base` helper (symlink-chain scan below the
  configured base plus nearest-existing-ancestor containment) before
  `create_dir_all` and again after it, run off Tokio executor threads. It
  applies to the single consumer move path: the `move` URI option backed by
  `move_to` (`preMove`/`moveFailed` do not exist in this crate).
- Deterministic Unix-gated tests for both defects plus normal-path tests.
- Minimal `crates/components/camel-file/CONTEXT.md` contract update.
- A `file-component` spec delta for consumer confinement.

Excluded: producer code, other crates, the documented concurrent-race
residual (alerts #11 / ruling item 9), GitHub state, archive, merge.

## Acceptance criteria

- A planted ancestor symlink in the move path rejects the move and the file
  stays in the polled directory; no directory or file is created outside the
  base for symlinks present at pre-validation.
- A symlink leaf presented to the consumer open fails closed; a FIFO is
  rejected as non-regular without blocking on open.
- A rejection clears the in-process lock, or attempts the rename-lock
  restoration (best effort, not guaranteed to succeed).
- Normal reads and moves still work, including a move into a nonexistent
  nested directory and a symlinked base directory; existing camel-file tests
  pass.
- Named tests (assertions explicit):
  - `consumer_move_rejects_planted_ancestor_symlink_unix`: base with symlink
    `moveto -> outside`, `move=moveto/new`; poll returns `Ok(None)`, source
    file still in base, `outside/new` absent.
  - `consumer_move_rejection_attempts_rename_lock_restore_unix`: same
    rejection with `readLock=Rename` in a fixture where restore can succeed;
    asserts source file restored at its original path and `.camel-lock`
    absent.
  - `consumer_open_symlink_leaf_fails_closed_unix`: symlink leaf candidate
    (outside secret target) handled through `poll_one_file` at the open
    boundary after scan (behavioral red needs no new helper symbols); asserts
    `Ok(None)`, no exchange delivered from the outside target, and the rename
    lock restored.
  - `consumer_open_fifo_rejected_without_blocking_unix`: writerless FIFO
    (`mkfifo`) probe run in a killable child process (`tokio::process` with
    `kill_on_drop(true)` and a `timeout` around `output()`, mirroring
    `tests/jms_crash_probe_cases.rs:124-134`; tokio `process` feature enabled
    for dev-dependencies only). Child calls the consumer open helper directly
    and asserts the type-rejection `io::ErrorKind::InvalidInput` (distinct
    from `ErrorKind::TimedOut`), then polls with `readTimeout=5000` (integer
    ms), asserts `Ok(None)`, and prints completion marker `FIFO_PROBE_OK`. A
    blocking regression turns into a timeout and failing test, not a hung
    suite.
  - `consumer_move_to_nested_nonexistent_dir_succeeds`: `move=a/b` creates
    `base/a/b` and moves the file there.
  - `consumer_move_to_nested_dir_succeeds_with_symlinked_base`: base is a
    symlink to a real dir, `move=a/b`; move succeeds under the canonicalized
    base.
  - `consumer_move_post_validation_failure_leaves_no_rename_unix`: a
    `#[cfg(test)]` post-create hook replaces the created target directory
    with a symlink to `outside`; asserts `Ok(None)`, source retained,
    in-process lock cleared, no file in `outside`.
- `openspec validate file-confine-open-move --type change --strict` passes.

## Risk budget

- Bug: rc-74n5d (P2). Source: alerts #14, #16.
- Affected crate: `camel-component-file` only.
- Acceptable risk: internal validation ordering in `poll_one_file`; no public
  API change. Out of bounds: changing producer confinement, breaking normal
  moves, or widening residual-race claims.
