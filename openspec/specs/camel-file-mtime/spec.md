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

### Requirement: Atomic-write durability lib tests precondition on the temp filesystem

The `camel-component-file` durable-write lib tests SHALL run their full assertion set
whenever the resolved temp directory is NOT detected as ntfs3, and SHALL skip with a
printed named reason only on Linux, only when `statfs` detection succeeds and reports
magic `0x7366746e` — because kernel ntfs3 is the best-supported explanation for the
rc-3680l flake (spurious `EINVAL` from fsync on healthy files via the unlocked
`ni_write_parents` race, D5; 45 s+ volume-wide write stalls, D1 family, that trip the
helper's configured write_timeout wrappers). On a magic non-match or on detection
failure the test SHALL run its full assertion set. The skip SHALL NOT be a static
`#[ignore]` and SHALL NOT remove any durability assertion; the production
`atomic_write` durability contract (temp fsync → rename → parent-dir fsync, errors
propagate) SHALL remain unchanged, verified by source diff (no non-test code changes
in this fix).

#### Scenario: durable test skips with a named reason on a detected ntfs3 tempdir

- **GIVEN** the lib test process resolves `tempfile::tempdir()` on an ntfs3
  filesystem — Linux, `statfs` succeeds and reports magic `0x7366746e`
  (e.g. `TMPDIR=/home/shared/tmp`)
- **WHEN** `atomic_write_durable_true_succeeds_and_persists_content` or
  `atomic_write_durable_still_persists_content_after_the_migration` starts
- **THEN** the test prints a reason to stderr naming the filesystem (ntfs3), the two
  kernel mechanisms, and rc-3680l, and returns without executing the write — visible
  with `cargo test -p camel-component-file atomic_write_durable -- --show-output`;
  separately, `cargo test -p camel-component-file` with the same `TMPDIR` exits 0
  (`atomic_write_durable_true_succeeds_and_persists_content`,
  `atomic_write_durable_still_persists_content_after_the_migration`)

#### Scenario: durable test runs full assertions on statfs non-match or detection failure

- **GIVEN** the resolved temp directory is on a filesystem whose detected magic is
  not `0x7366746e` (ext4, tmpfs — the default `TMPDIR` shapes), or `statfs`
  detection fails for any reason
- **WHEN** `atomic_write_durable_true_succeeds_and_persists_content` runs
- **THEN** `atomic_write` returns `Ok`, the target `out.bin` exists with bytes
  `[1, 2, 3, 4]`, and the directory scan filtered to entries named `out.bin` yields
  exactly 1 (the target survived). The test does NOT assert directory exclusivity or
  temp cleanup — its dir scan retains only `out.bin` entries before counting
  (`atomic_write_durable_true_succeeds_and_persists_content`)

- **GIVEN** the same non-ntfs3 or detection-failure precondition
- **WHEN** `atomic_write_durable_still_persists_content_after_the_migration` runs
- **THEN** `atomic_write` returns `Ok`, `sweep_stale_temps` runs with the 60 s
  threshold — no temp is planted before the sweep and the test does not assert
  directory contents before it — the target content equals the body bytes, the
  target mtime is at or after the pre-write timestamp minus the 1 s coarse-clock
  tolerance, and no `.tmp.*` file remains after the sweep
  (`atomic_write_durable_still_persists_content_after_the_migration`)

#### Scenario: production durability contract is untouched, verified by source diff

- **GIVEN** the atomic-write helper and its documented contract surface
  (`crates/components/camel-file/CONTEXT.md` — "Accepted names / values" `durable`
  bullet and "Forbidden silent behavior" fsync-order bullet; content-based citations,
  stable across the CONTEXT row insert this change makes)
- **WHEN** this change's source diff is inspected
- **THEN** no non-test source file is modified (the diff touches only the test
  module of `src/atomic_write.rs` and `CONTEXT.md`), the fsync order remains
  temp file → rename → parent directory, and fsync/rename/timeout errors continue
  to propagate as `CamelError` under the configured `write_timeout` (the tests pass
  a 5 s fixture value)
  (`atomic_write_durable_true_succeeds_and_persists_content`,
  `atomic_write_durable_false_succeeds_and_persists_content`)

