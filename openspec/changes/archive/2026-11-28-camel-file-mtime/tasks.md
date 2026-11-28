# Tasks: camel-file-mtime

All cargo commands run with `CARGO_TARGET_DIR=/home/shared/tmp/camel-file-mtime/target`
(export per shell). Worktree: `/home/shared/rust-camel-worktrees/camel-file-mtime`.
Probe conclusions are design input (design.md): owned file + read-only handle is
sufficient; no writable handle needed.

## camel-component-file

### Task 1.1: Migrate atomic_write test call sites to std File::set_times + prescribed tests

**Files:**
- `crates/components/camel-file/src/atomic_write.rs` (modified)
- `crates/components/camel-file/Cargo.toml` (modified)

**Steps:**
1. In `atomic_write.rs` `#[cfg(test)] mod tests` (currently only
   `use super::*;` + `use camel_component_api::Body;` at lines ~217-219):
   add three module-level single-module use lines (ADR-0091 style):
   `use std::fs;`, `use std::fs::File;`, `use std::fs::FileTimes;`. The
   per-test local `use std::fs;` lines (sweep tests, lines ~474/~503) become
   redundant and are deleted.
2. Replace the backdating call in `sweep_stale_temps_removes_old_preserves_fresh`
   (~line 483): `filetime::set_file_mtime(&stale, filetime::FileTime::from_system_time(old_time)).unwrap();`
   → `File::open(&stale).unwrap().set_times(FileTimes::new().set_modified(old_time)).unwrap();`
   (read-only handle suffices — probe case 1/3).
3. Same replacement in `sweep_stale_temps_ignores_non_matching_prefix`
   (~line 514) for `other_prefix`.
4. Add NEW test `mtime_is_set_via_std_file_times` to the test module
   (plain `#[tokio::test] async fn`, `()` return, `.unwrap()` style like the
   neighbours): create a temp file via `fs::write` in a `tempfile::tempdir()`,
   compute `let t = SystemTime::now() - Duration::from_secs(120);`, open the
   file, `set_times(FileTimes::new().set_modified(t)).unwrap()`, then re-read
   `fs::metadata(&p).unwrap().modified().unwrap()` and assert the mtime
   equals `t` within ±1s (filesystem timestamp granularity).
5. Add NEW test
   `mtime_update_works_on_a_read_only_owned_file_or_reports_the_permission_error`:
   gate it `#[cfg(unix)]` above the `#[tokio::test]` (repo convention,
   cf. `atomic_write.rs:337`, `disk_offload_tests.rs:358`); same
   `()`/`.unwrap()` style; add the local import
   `use std::os::unix::fs::PermissionsExt;` inside the test fn (needed for
   `Permissions::from_mode`). Create the file,
   `fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap()`,
   open READ-ONLY (`File::open`), set a past mtime via
   `FileTimes::new().set_modified(t)`. Accepted outcomes are `Ok(())` with
   mtime == `t` ±1s, or `Err` with
   `std::io::ErrorKind::PermissionDenied`; a panic, or any other error kind,
   fails the test. Restore mode 0644 (via `set_permissions`) before the test
   ends so `tempdir` cleanup stays trivial. (Owned 0444 + RO handle succeeds
   on Linux — probe case 3; the PermissionDenied branch is the documented
   fallback for platforms that reject it.)
6. Add NEW test
   `atomic_write_durable_still_persists_content_after_the_migration`: same
   `()`/`.unwrap()` style. `let body_bytes = b"durable-payload-630".to_vec();`
   build `Body::from(body_bytes.clone())`, take `let before = SystemTime::now();`,
   call the existing `atomic_write(&target, body, None, true,
   Duration::from_secs(5), &None, 0).await.unwrap()` (arg 4 `durable = true`,
   matching the sibling call at `atomic_write.rs:222` and the scenario title),
   then `sweep_stale_temps(dir.path(), ".tmp.", Duration::from_secs(60)).await.unwrap()`.
   Assert: `fs::read(&target).unwrap() == body_bytes`,
   `fs::metadata(&target).unwrap().modified().unwrap()
   >= before - Duration::from_secs(1)`, and `dir.path()` contains no file
   whose name starts with `.tmp.`. The 1s tolerance is required: Linux stamps
   a new inode with the coarse jiffy clock, so the mtime reads up to one tick
   earlier than the userspace `SystemTime::now()` reading taken just before
   the write; the strict `>= before` form fails on Linux (measured 900/900).
7. Delete `filetime = "0.2"` from `crates/components/camel-file/Cargo.toml`.
8. Run `cargo fmt --check -p camel-component-file` and
   `cargo clippy -p camel-component-file --all-targets -- -D warnings`
   (with `CARGO_TARGET_DIR` exported).

**Tests:** (executable spec)
- `mtime_is_set_via_std_file_times`: temp file exists with content → open +
  `set_times` past timestamp → `Ok(())` and metadata mtime == past timestamp ±1s.
  Command: `cargo test -p camel-component-file mtime_is_set_via_std_file_times`.
  Expected: before step 4 the filter matches no tests; after step 4 it
  compiles and passes.
- `mtime_update_works_on_a_read_only_owned_file_or_reports_the_permission_error`:
  0444 file → read-only open + set_times → `Ok` with mtime == past ±1s, or
  `Err` with kind exactly `PermissionDenied`; no other outcome.
  Command: `cargo test -p camel-component-file mtime_update_works_on_a_read_only_owned_file`.
  Expected: passes after step 5.
- `atomic_write_durable_still_persists_content_after_the_migration`: known body →
  atomic_write then 60s sweep → content identical, target mtime ≥ pre-write
  timestamp − 1s (coarse-clock tolerance), zero `.tmp.*` leftovers.
  Command: `cargo test -p camel-component-file atomic_write_durable_still_persists_content_after_the_migration`.
  Expected: passes after step 6.
- Existing `sweep_stale_temps_removes_old_preserves_fresh` and
  `sweep_stale_temps_ignores_non_matching_prefix`: unchanged assertions,
  new backdating mechanism. Command: `cargo test -p camel-component-file sweep_stale_temps`.
  Expected: pass after steps 2–3 (the filetime import is gone by then, so a
  stale `use` would be a compile error, not a silent pass).

**Acceptance:**
- `grep -rn "filetime" crates/components/camel-file/` returns no hits
  (source AND Cargo.toml).
- `git diff main...HEAD -- crates/components/camel-file/ | grep -c '^+.*allow(deprecated)'` → 0.
- `cargo test -p camel-component-file` exits 0 (all tests, incl. the
  `tests/file_polling_consumer_tests.rs` suite).
- `cargo clippy -p camel-component-file --all-targets -- -D warnings` exits 0.

- [x] 1.1

## camel-core

### Task 1.2: Migrate disk-offload sweeper test to std set_times + freshness contract test

**Files:**
- `crates/camel-core/src/cache/disk_offload_tests.rs` (modified)
- `crates/camel-core/Cargo.toml` (modified)

**Steps:**
1. In `disk_offload_tests.rs`: add module-level `use std::fs::File;` and
   `use std::fs::FileTimes;` (the `mod disk_offload_tests` block's
   `use super::*` carries neither — `disk_offload.rs:28-41`).
2. Replace the backdating call in `sweep_gcs_stale_tmp_by_age` (~line 780),
   keeping the file's `.expect("backdate a.tmp")` style:
   `filetime::set_file_mtime(&stale, filetime::FileTime::from_unix_time(two_hours_ago, 0)).expect("backdate a.tmp");`
   →
   `File::open(&stale).unwrap().set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(two_hours_ago as u64))).expect("backdate a.tmp");`
3. Remove the `filetime` import if one exists in the file (grep confirms the
   only use is line 780).
4. Add NEW test `cache_freshness_uses_the_documented_mtime_contract` next to
   `sweep_gcs_stale_tmp_by_age` (do NOT rename or modify the existing test
   beyond step 2). Mirror that test's fixture style exactly: tempdir with
   `a.tmp` and `b.tmp` created via `std::fs::write`; define
   `let two_hours_ago = SystemTime::now() - Duration::from_secs(2 * 3600);`
   (a `SystemTime`, not an i64 epoch); backdate `a.tmp` via `File::open` +
   `set_times(FileTimes::new().set_modified(two_hours_ago))`; assert the
   backdate took (`metadata.modified()` < `SystemTime::now() - 1h`); run
   `sweep_payload_dir(dir.path(), SystemTime::now(), Duration::from_secs(3600)).await`;
   assert `tmps_unlinked == 1`, `a.tmp` absent, `b.tmp` present.
5. Delete `filetime.workspace = true` from `crates/camel-core/Cargo.toml`.
6. Run `cargo fmt --check -p camel-core` and
   `cargo clippy -p camel-core --all-targets -- -D warnings`
   (with `CARGO_TARGET_DIR` exported).

**Tests:** (executable spec)
- `cache_freshness_uses_the_documented_mtime_contract`: `a.tmp` backdated 2h via
  std API (verified by metadata read-back), `b.tmp` fresh →
  `sweep_payload_dir(dir, now, 3600s)` → `tmps_unlinked == 1`, `a.tmp` gone,
  `b.tmp` present.
  Command: `cargo test -p camel-core cache_freshness_uses_the_documented_mtime_contract`.
  Expected: passes after step 4.
- `sweep_gcs_stale_tmp_by_age`: unchanged assertions; backdating now via std API.
  Command: `cargo test -p camel-core sweep_gcs_stale_tmp_by_age`.
  Expected: pass after step 2.
- `cargo test -p camel-core --lib cache::disk_offload` full module green.

**Acceptance:**
- `grep -rn "filetime" crates/camel-core/` returns no hits (source AND Cargo.toml).
- `git diff main...HEAD -- crates/camel-core/ | grep -c '^+.*allow(deprecated)'` → 0.
- `cargo test -p camel-core --lib` exits 0.
- `cargo clippy -p camel-core --all-targets -- -D warnings` exits 0.

- [x] 1.2

## workspace manifest + lock

### Task 1.3: Remove workspace dep, bump lock to filetime 0.2.30, declare component lane

**Files:**
- `Cargo.toml` (modified)
- `Cargo.lock` (modified)
- `AGENTS.md` (modified)

**Steps:**
1. Delete the `filetime = "0.2"` line from the root `Cargo.toml`
   `[workspace.dependencies]`.
2. Sync the lock edges WITHOUT changing versions:
   `CARGO_TARGET_DIR=/home/shared/tmp/camel-file-mtime/target cargo metadata >/dev/null`
   (run in the worktree) — this prunes exactly the two removed dependency
   edges from `Cargo.lock` (the ` "filetime",` lines at lock entries
   camel-file and camel-core) while `filetime` itself stays pinned at 0.2.29
   (still present transitively via `tar 0.4.46`).
3. Add one lane row to AGENTS.md `## COMPONENT LANES` lanes block: insert
   after the `camel-json-schema | local | cargo test -p camel-json-schema`
   row (the cluster is unsorted — do NOT reorder existing rows):
   `camel-component-file | local | cargo test -p camel-component-file`
   with a one-line `# --- camel-component-file: own tests/ + src cfg(test)` comment
   above it, in the file's established comment style. No other AGENTS.md edits.
4. Repo-wide migration proof: `grep -rn "filetime::" crates/ | wc -l` → 0;
   `grep -rn "filetime" --include=Cargo.toml crates/ Cargo.toml` → no hits.
5. Commit A — stage by explicit path: root `Cargo.toml`,
   `crates/components/camel-file/Cargo.toml`,
   `crates/camel-core/Cargo.toml`,
   `crates/components/camel-file/src/atomic_write.rs`,
   `crates/camel-core/src/cache/disk_offload_tests.rs`, `Cargo.lock`,
   `AGENTS.md` — and commit
   `refactor(deps): migrate filetime set_file_mtime to std File::set_times`.
   At this commit `cargo metadata --locked` must exit 0 (manifests and lock
   agree at filetime 0.2.29), and the staged lock diff contains no
   `version =` line change.
6. Pure version bump: `CARGO_TARGET_DIR=/home/shared/tmp/camel-file-mtime/target cargo update -p filetime --precise 0.2.30`
   (run in the worktree). The lock entry must read `0.2.30`.
7. Verify `cargo metadata --locked >/dev/null` exits 0 in the worktree.
8. Commit B — stage `Cargo.lock` only and commit
   `build(deps): bump filetime lock to 0.2.30` with body line:
   `Held bump from rc-gnzlt; filetime is now transitive-only via tar 0.4.46.`
   and trailer `Bd: rc-5jzr7`.

**Tests:** (executable spec)
- No new test code. Verification commands only:
  - Commit A: `cargo metadata --locked` → exit 0; staged `Cargo.lock` diff
    has no `version =` line change (only the two pruned ` "filetime",` edge
    lines).
  - Commit B: `git show --format= --numstat HEAD` touches only `Cargo.lock`;
    `git show HEAD -- Cargo.lock | grep '^[-+][^-+]'` prints exactly 4 lines
    (version + checksum for filetime, out and in).
  - `grep -rn "filetime::" crates/ | wc -l` → 0.
  - `grep -A1 'name = "filetime"' Cargo.lock` → `version = "0.2.30"` at HEAD.
  - `grep -c '^camel-component-file | local | cargo test -p camel-component-file$' AGENTS.md` → 1.

**Acceptance:**
- `cargo metadata --locked` exits 0 at commit A and at HEAD.
- Lock shows filetime 0.2.30 at HEAD; no workspace crate declares filetime.
- Lane row present exactly once in AGENTS.md.
- Two commits as specified (commit B touches only `Cargo.lock`); nothing else
  in the diff.

- [x] 1.3
