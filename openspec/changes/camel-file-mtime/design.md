# Design: camel-file-mtime

## Approach

Migrate the three `filetime::set_file_mtime` call sites in `crates/` to
`std::fs::File::set_times(FileTimes::new().set_modified(t))`, remove the
`filetime` direct dependency everywhere, and bump the lock to `filetime 0.2.30`
(lock-only, kept transitively by `tar`). The mandatory probe ran FIRST (before any
code) and is recorded verbatim below; it proves the migration is
behavior-preserving on Linux for every case the call sites can reach.

### Probe (mandatory design input) — verbatim output

Environment: rustc 1.99.1 (58cf8f9c3 2026-10-13), Linux 6.18.64, glibc
futimens/utimensat. Probe crate at `/home/shared/tmp/camel-file-mtime/probe`.

```
# probe owned cases (uid 1000, rustc 1.99.1, linux 6.18.64)
1. File::open (RO handle) + set_times, owned 0644 file: OK
   mtime now: SystemTime { tv_sec: 1795825799, tv_nsec: 725972618 }
2. open .write(true) + set_times, owned 0644 file: OK
3. RO handle + set_times, owned-but-0444 file: OK
3b. open .write(true) on owned 0444 file, then set_times: ERR Permission denied (os error 13) (kind=PermissionDenied)
4. filetime::set_file_mtime (utimensat path) on owned 0444 file: OK
4b. filetime::set_file_mtime on foreign-owned /etc/hostname: ERR Read-only file system (os error 30) (kind=ReadOnlyFilesystem)
4c. File::open (RO) + set_times on foreign-owned /etc/hostname: ERR Read-only file system (os error 30) (kind=ReadOnlyFilesystem)
5. set_modified(SystemTime::now()) RO handle, owned file: OK
probe done
# probe foreign cases (as nobody, uid 65534, root-owned 0666 file on writable fs)
uid=65534
F1. write-handle open + set_times, FOREIGN-owned file: ERR Operation not permitted (os error 1) (kind=PermissionDenied)
F2. RO-handle open + set_times, FOREIGN-owned file: ERR Operation not permitted (os error 1) (kind=PermissionDenied)
F3. filetime::set_file_mtime (path utimensat), FOREIGN-owned: ERR Operation not permitted (os error 1) (kind=PermissionDenied)
F4. write-handle + set_modified(now), FOREIGN-owned file: ERR Operation not permitted (os error 1) (kind=PermissionDenied)
```

Cases 4b/4c first hit a read-only mount (EROFS) and were re-run on a writable
filesystem (F1–F4, file created via sudo as root:root mode 0666, probe run as
`nobody`).

**Probe conclusions:**

1. `File::set_times` on a read-only handle: **succeeds** for a file the caller
   owns (arbitrary past timestamp applied, verified by re-reading mtime).
2. Same with `.write(true)`: succeeds.
3. Owned file that is otherwise read-only (mode 0444), read-only handle:
   **succeeds** — ownership, not write permission, gates arbitrary mtime changes.
3b. Opening an owned 0444 file with `.write(true)` fails with EACCES at `open`
    time — the write-handle route is the wrong shape for read-only files.
4. Ownership requirement: for a **foreign-owned** file both APIs fail identically
   with `EPERM` (`Operation not permitted`), with a writable handle or a
   read-only handle, for arbitrary timestamps and for `UTIME_NOW`-equivalent
   (`set_modified(SystemTime::now())`). Linux grants mtime changes to the file
   owner or CAP_FOWNER only; neither API lets write access bypass it. The
   path-based API (`filetime`/utimensat) and the handle-based API
   (std/futimens) are **equivalent on Linux in every probed case**.
5. What the call sites actually need (read, not guessed): **all three `filetime`
   call sites are test code, and every tested file is created by the same test
   immediately before the call via `fs::write`** — owned by the test process,
   mode 0644. A writable or read-only handle is trivially obtainable; no
   read-only or foreign-owned path can reach a set-mtime call anywhere in the
   tree. Production code never sets mtime: camel-file's `sweep_stale_temps`
   *reads* mtime via `entry.metadata()` (`atomic_write.rs:201`) and camel-core's
   payload sweeper unlinks by filename-encoded death epoch + mtime age. The
   "cache eviction may be foreign-owned/read-only" concern from the mission
   brief does not exist in this codebase: eviction deletes files (unlink
   needs only directory write), it never rewrites their timestamps.

### Implementation

Prescribed-test inventory (new vs existing):

- `mtime_is_set_via_std_file_times` — NEW, `camel-component-file`
  `atomic_write.rs` test module.
- `mtime_update_works_on_a_read_only_owned_file_or_reports_the_permission_error`
  — NEW, `camel-component-file` `atomic_write.rs` test module (0444 file +
  read-only handle; restores 0644 in cleanup).
- `atomic_write_durable_still_persists_content_after_the_migration` — NEW,
  `camel-component-file` `atomic_write.rs` test module (60s sweep threshold,
  per the blessed scenario).
- `cache_freshness_uses_the_documented_mtime_contract` — ADDED NEXT TO the
  existing `sweep_gcs_stale_tmp_by_age` in `camel-core`
  `disk_offload_tests.rs`. The existing test is NOT renamed; it stays and
  keeps asserting the sweep contract, with only its backdating mechanism
  migrated to the std API. "Existing sweep tests keep passing unchanged in
  behavior" therefore holds: same assertions, new mtime-setting mechanism.

- `camel-component-file` `atomic_write.rs` (both sites inside `#[cfg(test)] mod
  tests`, lines ~483/~514): replace
  `filetime::set_file_mtime(&stale, filetime::FileTime::from_system_time(old_time))`
  with `File::open(&stale)?.set_times(FileTimes::new().set_modified(old_time))`
  (read-only handle suffices per probe cases 1/3; the test already owns the file).
  No local helper: the replacement is a one-liner at each site, and requirement 1
  permits a helper but does not require one when the direct call is clearer.
- `camel-core` `disk_offload_tests.rs` (~line 780): same replacement with
  `from_unix_time` seconds carried over as a `SystemTime`.
- Remove `filetime = "0.2"` from `crates/components/camel-file/Cargo.toml`,
  `filetime.workspace = true` from `crates/camel-core/Cargo.toml`, and
  `filetime = "0.2"` from the root `[workspace.dependencies]`.
- Lock: `cargo update -p filetime --precise 0.2.30` — `tar 0.4.46` keeps
  `filetime` in the lock (`cargo tree -i filetime` shows tar as the only
  reverse dep after removal), so the entry survives but moves to 0.2.30.
  Commit separately, verify `cargo metadata --locked` exits 0.
- Add lane row `camel-component-file | local | cargo test -p camel-component-file`
  to AGENTS.md `## COMPONENT LANES` (crate has `tests/file_polling_consumer_tests.rs`
  — an integration surface with no lane entry; the sweep would fail `NO LANE`).

### Mtime semantics the features depend on

- **Atomic-write durability / temp GC (camel-file):** `sweep_stale_temps` deletes
  `.tmp.*` files whose mtime is older than the staleness threshold. Tests
  backdate mtime to drive the sweep; the production writer leaves fresh mtime on
  creation, so a just-written temp survives.
- **Disk offload freshness (camel-core):** the payload sweeper unlinks dead blobs
  by filename death epoch and `*.tmp` leftovers by mtime age
  (eip-cache "Payload sweeper for offloaded blobs": "tmp crash leftovers are GC'd
  by age"). The `sweep_gcs_stale_tmp_by_age` test backdates mtime to exercise it.
  These eip-cache scenarios are preserved verbatim — this change modifies how
  tests SET mtime, not the contract.

## Affected crates

- `camel-component-file`: test-module call sites + prescribed tests; dep removed.
- `camel-core`: `disk_offload_tests.rs` call site + prescribed test; dep removed.
- workspace `Cargo.toml` / `Cargo.lock`: dep removed / lock bump.
- AGENTS.md: one lane row (no gate text changes).

## Architecture boundaries

No production behavior change; data/control plane untouched. camel-core keeps
Contract C1 (`Err`-surfacing, ADR-0023) semantics — the sweeper tests only
change how fixture mtime is set. The deprecation ratchet (ADR-0090,
`allow-deprecated-ratchet` spec) stays green: no `#[allow(deprecated)]` is
added, so the ratchet file is not raised (mission 629 territory untouched).

## Alternatives considered

- **`std::fs::set_times` (path-based, stable 1.82+)**: rejected — the
  workspace MSRV is 1.96 (`Cargo.toml:65`), and the path-based std API is
  gated at rustc ≥ 1.99 by filetime's `build.rs` `rust_199` cfg
  (`std::fs::set_times`'s stabilization cycle tracks the same deprecation
  machinery); `File::set_times` (1.75) fits within MSRV.
- **Keep `filetime` behind one documented helper**: rejected — the probe shows
  std is a drop-in at every reachable case, so carrying a deprecated-calling
  dependency buys nothing and blocks the held bump.
- **`#[allow(deprecated)]`**: forbidden by the mission order and failed by the
  mission-625 ratchet.
