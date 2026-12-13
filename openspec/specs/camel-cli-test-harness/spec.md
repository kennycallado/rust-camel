# camel-cli-test-harness Specification

## Purpose
TBD - created by archiving change cli-tmpdir-footprint. Update Purpose after archive.
## Requirements
### Requirement: Shared ArtifactScratch type

The camel-cli integration-test harness SHALL provide one shared type in `crates/camel-cli/tests/common/mod.rs`:

```rust
pub struct ArtifactScratch {
    dir: tempfile::TempDir,
    _guard: std::sync::MutexGuard<'static, ()>,
}
```

The `dir` field precedes the guard so dropping the value deletes the directory tree before the mutex guard is released. The guard comes from a process-static `Mutex<()>` with poison recovery (`PoisonError::into_inner`). The fields stay private; the type exposes a `path()` accessor and `Deref<Target = Path>` so a migrated test binds `let dir = ArtifactScratch::new();` and every existing `dir.path()` / `dir.join(...)` call site keeps compiling unchanged. `ArtifactScratch::new()` first runs the once-per-process dead-PID sweep (see the sweep requirement), then creates the directory with `tempfile::Builder` under `std::env::temp_dir()` named `camel-cli-scratch-<pid>-XXXX`. A test uses exactly ONE scratch alive at a time in its thread: multi-case tests wrap each case in its own scope with its own scratch, so the previous scratch drops before the next is created. While one `ArtifactScratch` exists, the mutex is held: a second `try_lock` on the static mutex yields `WouldBlock`. There is no cross-process lock (cargo runs test binaries sequentially; concurrent lane invocations are accepted at ~0.6 GiB each).

#### Scenario: A second scratch cannot start while one exists

- **Given** a test holding one live `ArtifactScratch`
- **When** another thread calls `try_lock` on the harness's static scratch mutex
- **Then** the call returns `WouldBlock`

#### Scenario: Dropping the scratch removes the directory and frees the lock

- **Given** an `ArtifactScratch` whose directory has been populated with files
- **When** the `ArtifactScratch` is dropped
- **Then** the directory and its full subtree are gone, and the mutex can be acquired again (the lock is free)

### Requirement: Every compile-spawning test in the four suites uses ArtifactScratch

Every test in `compile_command_test.rs`, `compile_asset_test.rs`, `config_compile_parity.rs`, and `compiled_asset_manifest_test.rs` that runs `camel compile` with an output path SHALL take an `ArtifactScratch` for its whole body and place its output beneath `scratch.dir.path()`, whatever exit status it expects — rejection-path compiles included, with no classification by outcome. Coverage is established by an audit of every `CARGO_BIN_EXE_camel` spawn site in those four files, recorded in the tasks, distinguishing compile-spawning tests from tests that only run or inspect an existing artifact (which keep their existing `TempDir`s). Tests in the four suites that run `camel compile` continue to assert the same behavior as before; no assertion is weakened. `compiled_artifact_test.rs` is not modified by this requirement.

#### Scenario: Audit covers every spawn site in the four suites

- **Given** the list of `CARGO_BIN_EXE_camel` spawn sites in the four files
- **When** each site is marked compile-spawning or artifact-run-only
- **Then** every compile-spawning test constructs an `ArtifactScratch` at the top of its body, including the rejection-path compiles

#### Scenario: A rejection-path compile is still scratch-bound

- **Given** a test in `compile_command_test` that invokes `camel compile` expecting exit 2
- **When** the compile runs
- **Then** its output path lives under the test's `ArtifactScratch` directory, and the directory is deleted when the test body ends

### Requirement: Dead-PID prefix sweep

Once per process, before the first `ArtifactScratch` is created, the harness SHALL scan `std::env::temp_dir()` for directories named `camel-cli-scratch-<pid>-*` and remove those whose PID is confirmed dead: `kill(pid, 0)` returning `ESRCH` means remove; success or `EPERM` means keep. The sweep SHALL never touch `.tmpXXXXXX` entries or any other name. A sweep racing an orphaned compile child is accepted as harmless.

#### Scenario: Sweep removes a dead-PID scratch and keeps live and legacy entries

- **Given** `temp_dir()` containing a `camel-cli-scratch-<deadpid>` directory whose PID comes from a spawned-and-reaped child, a `camel-cli-scratch-<livepid>` directory for the running test's own PID, and a legacy `.tmpXXXXXX` directory
- **When** the sweep runs
- **Then** the dead-PID directory is removed and the live-PID and `.tmpXXXXXX` directories are kept

### Requirement: Roundtrip fixture root uses roomiest-fit

`compiled_asset_roundtrip_test`'s local fixture root selection SHALL change from first-qualifying-candidate to roomiest-above-requirement (its 3 GiB requirement unchanged): among the candidates that meet the requirement, the one with the most free space wins. `compiled_artifact_test` is untouched and keeps its existing guarded roomiest-fit root.

#### Scenario: Roundtrip prefers the roomier candidate

- **Given** a temp-directory candidate with more free space than the workspace-target candidate, both above the 3 GiB requirement
- **When** the roundtrip suite resolves its fixture root
- **Then** the temp-directory candidate (roomier) is chosen

### Requirement: No assertion weakened

The change SHALL NOT weaken any test assertion: every compile in the four suites still produces a real binary and the existing failure-path, trailer, manifest, and rejection assertions remain in force. `compiled_artifact_test` is not modified. The change adds structural tests only (exclusivity and drop order; nothing timed) and bounds the footprint by measurement recorded in the change park: ext4 TMPDIR peak at most 1 GiB, ntfs3 run green with total harness-owned bytes at most 8 GiB, and a SIGKILL probe showing no `camel-cli-scratch-<deadpid>-*` residue after one further suite run with TMPDIR `du` back within 100 MiB of its pre-run level.

#### Scenario: Compile assertions survive the migration

- **Given** the four suites after the migration
- **When** the lane runs
- **Then** every test passes with its original assertions intact, and no assertion was deleted or loosened in the migration diff

#### Scenario: A killed test binary leaves no scratch residue

- **Given** `compile_command_test` started and SIGKILLed once a `camel-cli-scratch-<pid>` directory exists
- **When** a suite that invokes the sweep (its `ArtifactScratch::new()` runs the startup sweep) runs once more under the same probe TMPDIR, and TMPDIR `du` is compared to the pre-run level
- **Then** no `camel-cli-scratch-<deadpid>-*` directory remains and TMPDIR is within 100 MiB of its pre-run level

