# Tasks: atomic-write-flake

## camel-component-file (test module)

### Task 1.1: Test-side ntfs3 precondition for the two durable tests

**Files:**
- `crates/components/camel-file/src/atomic_write.rs` (modified — test module only; no non-test source changes)

**Steps:**
1. In the `#[cfg(test)] mod tests` of `crates/components/camel-file/src/atomic_write.rs`, add a helper `fn tempdir_is_ntfs3(_path: &Path) -> bool` (underscore-prefixed binding keeps the non-Linux cfg arm lint-clean; the Linux arm reads `_path`):
   - `#[cfg(target_os = "linux")]` body — pin this exact shape: `use std::ffi::CString;` and `use std::mem::MaybeUninit;` INSIDE the cfg-gated body (never at module level; non-Linux targets must stay clean — workspace lints set `unused_imports = "warn"`). Build the path: `let c_path = match CString::new(_path.as_os_str().as_encoded_bytes().to_vec()) { Ok(s) => s, Err(_) => return false };` (interior NUL is impossible for a `tempfile` dir but the `Result` is handled — every failure path returns `false`; `as_encoded_bytes` is stable since 1.74, workspace MSRV 1.97). Allocate `let mut buf = MaybeUninit::<libc::statfs>::uninit();` and call `let rc = unsafe { libc::statfs(c_path.as_ptr(), buf.as_mut_ptr()) };` — libc's `statfs` takes `*const c_char, *mut statfs` and returns `c_int`; there is NO `Result`. Read `f_type` ONLY after `rc == 0`: `let buf = unsafe { buf.assume_init() }; buf.f_type as u32 == 0x7366746e` (kernel `NTFS3_SUPER_MAGIC`, `include/uapi/linux/magic.h`). Any non-zero `rc` → `false`. SAFETY comments required: (a) on the `statfs` call — `c_path` is a valid NUL-terminated allocation and `buf.as_mut_ptr()` is a valid for-write pointer to an uninit `statfs_t` the call fully initializes on success; (b) on `assume_init` — `statfs` returned `0`, which per its contract means the buffer was fully initialized.
   - `#[cfg(not(target_os = "linux"))]` body: `false` (detection is Linux-only per spec; non-Linux always runs full assertions).
   - Failure enumeration (all → `false`): `CString::new` Err, nonexistent path, permission, syscall unavailable, any non-zero `statfs` return — detection failure runs the original assertions, per spec scenario 2.
2. Add unit test `statfs_detection_failure_reports_not_ntfs3`: `#[test]` calling `tempdir_is_ntfs3(Path::new("/nonexistent-path-rc-3680l-probe"))` and asserting it returns `false`.
3. Wire the skip into BOTH durable tests as the first statements after `let dir = tempfile::tempdir().unwrap();`. Each message leads with its own literal test-fn name and lists THAT test's actual assertions (no placeholder tokens). For `atomic_write_durable_true_succeeds_and_persists_content` the guard is exactly:
   ```rust
   if tempdir_is_ntfs3(dir.path()) {
       eprintln!(
           "skipping: atomic_write_durable_true_succeeds_and_persists_content — \
            tempdir is on ntfs3 (statfs magic 0x7366746e). Kernel ntfs3 can return \
            spurious EINVAL from fsync on healthy files (unlocked ni_write_parents \
            race, ntfs3-deadlock-lab D5) and stall writes 45s+ (D1 family), \
            tripping the write_timeout wrappers — neither defect was observed on \
            ext4/tmpfs during the rc-3680l probe. The skipped assertions are: \
            atomic_write returns Ok, the target out.bin exists with bytes \
            [1, 2, 3, 4], and the directory scan filtered to entries named \
            out.bin yields exactly 1. Run on a POSIX-local TMPDIR (ext4/tmpfs) \
            to execute them."
       );
       return;
   }
   ```
   Repeat identically in `atomic_write_durable_still_persists_content_after_the_migration`, changing only the leading name to `skipping: atomic_write_durable_still_persists_content_after_the_migration — tempdir is on ntfs3` and the skipped-assertions sentence to `The skipped assertions are: atomic_write returns Ok, sweep_stale_temps runs with the 60s threshold, the target content equals the body bytes, the target mtime is at or after the pre-write timestamp minus 1s, and no .tmp.* file remains after the sweep.` Keep both tests' existing assertions untouched below the guard.
4. Verify the skip branch with the ntfs3 TMPDIR — this step owns the visible named reasons: `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/atomic-write-flake/target cargo test -p camel-component-file --lib atomic_write_durable -- --show-output` — exit 0; the displayed output shows BOTH named skip reasons and each contains BOTH mechanisms (`EINVAL`/`ni_write_parents` and the 45s+ stall wording) plus `ntfs3` and `rc-3680l`; `atomic_write_durable_false_succeeds_and_persists_content` runs normally (no skip text).
5. Verify the FULL crate suite under the same ntfs3 TMPDIR — exit-zero check only: `TMPDIR=/home/shared/tmp CARGO_TARGET_DIR=/home/shared/tmp/atomic-write-flake/target cargo test -p camel-component-file` — exit 0 (skip text visibility is NOT checked here: libtest captures successful-test stderr in this mode).
6. Verify the full-assertion path on a POSIX-local TMPDIR: `CARGO_TARGET_DIR=/home/shared/tmp/atomic-write-flake/target TMPDIR=/tmp cargo test -p camel-component-file --lib atomic_write_durable -- --show-output` — exit 0; in the displayed output both named durable tests PASS and neither skip reason appears.
7. Worktree gates, each exit 0: `cargo fmt --check --all`; `cargo clippy -p camel-component-file --all-targets -- -D warnings`; `cargo xtask lint-test-sleep`; `cargo xtask lint-unwrap`; `openspec validate atomic-write-flake --type change`.

**Tests:**
- `statfs_detection_failure_reports_not_ntfs3`: setup — none (static path); action — call `tempdir_is_ntfs3` on a nonexistent path; assert — returns `false` (detection failure ⇒ full assertions run). command — `TMPDIR=/tmp cargo test -p camel-component-file --lib statfs_detection_failure_reports_not_ntfs3`; expected — pass (new).
- `atomic_write_durable_true_succeeds_and_persists_content` (existing, modified guard): setup — tempdir on ext4/tmpfs; action — run test; assert — unchanged full assertion set (Ok, `[1,2,3,4]` content, filtered `out.bin` count 1); command — step 6; expected — pass before and after this task.
- `atomic_write_durable_still_persists_content_after_the_migration` (existing, modified guard): setup — tempdir on ext4/tmpfs; action — run test; assert — unchanged full assertion set (Ok, sweep, content equality, mtime ≥ before − 1s, no `.tmp.*` after sweep); command — step 6; expected — pass before and after this task.
- Skip branch (verification command, not a committed test — the flake is environmental): steps 4 and 5 above.

**Acceptance:**
- Commands in steps 4, 5 and 6 exit 0.
- Step 4's displayed output contains both skip reasons with `ntfs3`, `EINVAL`, `ni_write_parents`, `rc-3680l`; step 6's displayed output contains NO skip reason and both named tests pass.
- Patch inspection (spec scenario 3): `git -C <worktree> diff -- crates/components/camel-file/src/atomic_write.rs` shows ONLY test-module changes — the helper, the new unit test, and exactly one guard block added inside EACH of the two named durable tests; the two tests' original assertion lines are intact (diff context shows them unchanged).
- All step-7 gates exit 0; no new `unwrap()` outside the existing test unwraps (`cargo xtask lint-unwrap` passes).

- [x] 1.1

## camel-file docs + tracker

### Task 2.1: CONTEXT.md test-environment precondition row

**Files:**
- `crates/components/camel-file/CONTEXT.md` (modified — documentation only)

**Steps:**
1. In `crates/components/camel-file/CONTEXT.md`, directly below the `durable` bullet in "Accepted names / values" (after the bullet ending "…users who want lenient behavior leave `durable=false`."), add one bullet:
   - **Test-environment precondition (rc-3680l)**: the two `durable=true` lib tests
     (`atomic_write_durable_true_succeeds_and_persists_content`,
     `atomic_write_durable_still_persists_content_after_the_migration`) skip with a
     printed named reason when their tempdir is on ntfs3 (`statfs` magic
     `0x7366746e`, e.g. `TMPDIR=/home/shared/tmp`): kernel ntfs3 can return spurious
     `EINVAL` from fsync on healthy files (unlocked `ni_write_parents` race, D5) and
     stall writes 45 s+ (D1 family), tripping the configured write_timeout wrappers —
     neither defect was observed on ext4/tmpfs during the rc-3680l probe. Point
     `TMPDIR` at a POSIX-local filesystem (ext4/tmpfs) to execute the full
     assertions. This precondition is test-side only; the production durability
     contract above is unchanged.
2. Keep the edit inside the existing section; do not renumber or reorder other bullets.

**Tests:**
- None (documentation change; verified by the grep below).

**Acceptance:**
- `grep -c "rc-3680l" crates/components/camel-file/CONTEXT.md` returns ≥ 1.
- `cargo xtask lint-context-citations` exits 0.
- The production-contract bullets above the insert are byte-identical (`git diff` shows only the added block).

- [x] 2.1

### Task 2.2: bd rc-3680l description update (conductor-executed from repo root)

**Files:**
- none (bd record update; bd operations run from `/home/kenny/dev/rust-camel`, never from the worktree)

**Steps:**
1. From `/home/kenny/dev/rust-camel` (repo root — bd reads `.beads` there), FETCH the current description first (`bd show rc-3680l --json`, read the `description` field): `bd update --description` REPLACES the description, it does not append. Then pass the MERGED text = the fetched existing description verbatim + the appended mechanism block below, as one `bd update rc-3680l --description "<merged text>"` invocation. The appended mechanism block: probe executed 2026-12-13 (mission 719); classification (a) environment — best-supported explanation: kernel ntfs3 defects (spurious EINVAL from fsync via unlocked ni_write_parents race, D5; 45s+ volume stalls, D1 family) tripping the durable-only fsync path / write_timeout wrappers; not reproduced in 79 logged targeted runs + 1 exact-shape full sweep (P5b exit 0); exact panic text unrecoverable. Fix (change atomic-write-flake): the two durable=true tests skip with a printed named reason when the tempdir is ntfs3 (statfs magic 0x7366746e); full assertions unchanged elsewhere; durability contract untouched. CONTEXT row in crates/components/camel-file/CONTEXT.md.
2. Confirm with `bd show rc-3680l --json` from repo root: description contains BOTH the original mission-702 filing context (its opening sentence) AND the merged mechanism block (`mission 719` and `atomic-write-flake`).

**Tests:**
- None (tracker record).

**Acceptance:**
- `bd show rc-3680l --json` (from repo root) shows the updated description.

- [x] 2.2
