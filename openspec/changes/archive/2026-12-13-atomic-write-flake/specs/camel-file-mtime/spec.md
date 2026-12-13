## ADDED Requirements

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
