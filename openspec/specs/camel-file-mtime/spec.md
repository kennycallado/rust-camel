# camel-file-mtime Specification

## Purpose
camel-file sets file modification times with the standard library (`File::set_times` with `FileTimes::set_modified`) instead of the `filetime` crate. On Linux both need the caller to own the file to set an arbitrary mtime, so the substitution preserves behaviour for every case this codebase reaches: production only reads mtime, and cache eviction unlinks rather than rewriting timestamps. `filetime` is gone from the direct dependency set and remains only transitively through `tar`.
## Requirements
### Requirement: Mtime backdating uses the std file-times API

The `camel-component-file` and `camel-core` test suites SHALL set a file's
mtime through `std::fs::File::set_times` with `FileTimes::set_modified` on an
open handle, and no direct `filetime` crate call SHALL remain in `crates/`.
No deprecation suppression (`#[allow(deprecated)]`) SHALL be introduced.

#### Scenario: mtime is set via the std file-times API

- **GIVEN** a temp file created by the test with known content
- **WHEN** the test opens the file and calls `set_times` with
  `set_modified` at a past timestamp
- **THEN** reading the metadata back yields the modified timestamp
  (`mtime_is_set_via_std_file_times`)

#### Scenario: mtime update works on a read-only owned file via a read-only handle

- **GIVEN** a file the test process owns whose permission bits are 0444
- **WHEN** the test opens it read-only and sets a past mtime via
  `File::set_times`
- **THEN** the result is `Ok` and the re-read mtime equals the past
  timestamp, or the error kind is `io::ErrorKind::PermissionDenied` (never
  a panic or any other kind)
  (`mtime_update_works_on_a_read_only_owned_file_or_reports_the_permission_error`)

  Note (non-normative, probe evidence): for a foreign-owned file both the
  std handle-based API and the previous path-based API fail with `EPERM`
  (design.md probe cases F1–F3); this branch is not exercised by the test,
  which cannot create a second-uid file.

### Requirement: Temp-file GC freshness is mtime-based

The `camel-file` temp sweeper SHALL classify leftover temp files by mtime age
against the staleness threshold, and the disk-offload payload sweeper SHALL
unlink `*.tmp` crash leftovers older than `payload_sweep_interval` by mtime age
(preserving the eip-cache "Payload sweeper for offloaded blobs" scenarios
verbatim). Files written by the atomic-write path SHALL keep fresh creation
mtimes so a just-written temp survives a sweep.

#### Scenario: cache freshness uses the documented mtime contract

- **GIVEN** a `payload_dir` containing one `*.tmp` file whose mtime is backdated
  (via the std file-times API) beyond the sweep interval and one fresh tmp
- **WHEN** the payload sweeper runs
- **THEN** the backdated tmp is unlinked and the fresh tmp survives
  (`cache_freshness_uses_the_documented_mtime_contract`)

#### Scenario: atomic write durability persists content after the migration

- **GIVEN** an atomic write of a known body to a target path
- **WHEN** `sweep_stale_temps` runs with a 60s threshold
- **THEN** the target content equals the body, the target mtime is at or
  after the timestamp taken just before the write minus a 1s tolerance (the
  kernel's coarse inode clock can stamp a new file slightly earlier than
  the userspace reading), and no `.tmp.*` file remains
  (`atomic_write_durable_still_persists_content_after_the_migration`)

### Requirement: filetime is not a direct dependency

The workspace SHALL NOT declare `filetime` as a direct dependency of any
workspace crate; the `Cargo.lock` entry SHALL survive only as `tar`'s
transitive dependency, pinned at 0.2.30 or newer (unblocking rc-gnzlt) —
the deprecation warning cannot surface in the workspace clippy run because
no workspace source calls filetime.

#### Scenario: lock bump is locked-consistent

- **GIVEN** the migrated workspace with the lock bumped to `filetime 0.2.30`
- **WHEN** `cargo metadata --locked` runs
- **THEN** it exits 0 (manifest and lock agree) and `grep -r "filetime::"
  crates/` returns no source hits

