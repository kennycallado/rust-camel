# Design: cli-tmpdir-footprint

Per the e_opus ruling of 2026-12-13 (`.opencode/fleet/inbox/reference/ruling-eopus-721-2026-12-13.md`), this design is deliberately minimal. The earlier floors / skip / cross-process-lock / reaper-liveness machinery is dropped.

## Glossary

- **camel-cli integration-test harness**: the Cargo integration-test suites under `crates/camel-cli/tests/`.
- **Compiled artifact**: the full executable plus its trailer (CONTEXT-MAP.md definition) — each `camel compile` output embeds a copy of the `camel` binary, ~290 MB here.

## Inventory

Lane: `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`. Cargo runs test binaries sequentially; parallelism is libtest threads within a binary (12 on this host).

| Test target | Disposition |
|---|---|
| compiled_artifact_test | NOT the culprit — untouched. Its guarded roomiest-fit root (8 GiB gate) steers the 14-fixture cache (~4.5 GiB, measured 6.92 GiB peak, bd rc-bpwa4). |
| compiled_asset_roundtrip_test | One-line change: its local fixture root goes from first-fit to roomiest-fit (3 GiB requirement unchanged). |
| compile_command_test (31 tests), compile_asset_test (18), config_compile_parity (15), compiled_asset_manifest_test (1) | THE CULPRITS — bare `tempfile::tempdir()`, each compile writes a ~290 MB artifact with no kill-safe cleanup. Every test that runs `camel compile` with an output path takes an `ArtifactScratch` for its whole body. |
| ~30 small-file suites (job_*, run_*, lint_*, new_test, …) | Unchanged — KiB–MiB scale, RAII TempDir, < 100 MiB total transient. |
| lint_catalog_gates, test_scenario_cli_e2e | cfg-gated empty in this lane. |

Baseline cold run (unbounded harness, `TMPDIR` on `/home/shared/tmp`): **7.06 GiB peak, exit 0** — see Measurement.

## Mechanism

One type in `tests/common/mod.rs`:

```rust
pub struct ArtifactScratch {
    dir: tempfile::TempDir,                    // first: deleted before the guard releases
    _guard: std::sync::MutexGuard<'static, ()>,
}
```

- The guard comes from a process-static `Mutex<()>` with poison recovery (`PoisonError::into_inner` on the `Err` of `lock()`).
- `ArtifactScratch::new()` runs the once-per-process sweep (`OnceLock`), then creates `TempDir` via `tempfile::Builder` with prefix `camel-cli-scratch-<pid>-` under `std::env::temp_dir()` — the random suffix gives the `camel-cli-scratch-<pid>-XXXX` shape.
- **Exclusivity**: while one scratch exists, the mutex is held — a second `try_lock` gets `WouldBlock`. Within one test binary the compile-spawning tests therefore serialise (12 threads → 1 writer at a time, ~0.6 GiB live per test body: artifact plus its deploy copies inside the scratch). The type keeps its fields private and exposes `pub fn path(&self) -> &Path` plus `Deref<Target = Path>`, so migrated tests bind `let dir = ArtifactScratch::new();` and every existing `dir.path()` / `dir.join(...)` call keeps compiling unchanged; exactly one scratch is alive at a time per thread (multi-case tests scope each case).
- **No cross-process lock**: cargo runs test binaries one after another. Concurrent lane invocations from different agents are accepted (each holds at most ~0.6 GiB).
- **Drop order**: `dir` is declared before `_guard`, so dropping an `ArtifactScratch` deletes the directory tree before the mutex releases — the next writer never starts on a not-yet-deleted directory.
- **Sweep**: once per process, before the first scratch is created, scan `temp_dir()` for the `camel-cli-scratch-` prefix, parse the PID, and `kill(pid, 0)`: `ESRCH` → `remove_dir_all`; `EPERM` or success → keep. It never touches `.tmpXXXXXX`. A sweep racing an orphaned compile child is harmless: the output is already garbage and the space frees on close. Residue in an abandoned fresh TMPDIR belongs to whoever chose that TMPDIR: documented, not engineered around.

**Adoption**: every test in the four culprit suites that runs `camel compile` with an output path binds `let dir = ArtifactScratch::new();` at the top of its body (the type's `path()` accessor and `Deref<Target = Path>` keep every existing `dir.path()` / `dir.join(...)` call compiling unchanged), whatever exit status it expects (rejection-path compiles included; no outcome classification). ONE scratch is alive at a time per thread: multi-case tests with shadowed `dir` re-declarations wrap each case in its own scope with its own scratch (a shadowed binding's predecessor is still alive while the replacement's `new()` locks the mutex — per-case scoping avoids that deadlock); helpers typed `&tempfile::TempDir` change to `&Path`; generic `AsRef<Path>` call sites (`Command::current_dir`) use `dir.path()` explicitly. Tests that only run or inspect an existing artifact keep their existing `TempDir`s. The audit enumerates every `CARGO_BIN_EXE_camel` site in the four suites and marks compile-spawning tests; the audit list lives in the tasks.

**Roundtrip**: `compiled_asset_roundtrip_test::fixture_root` switches from first-qualifying-candidate to roomiest-above-requirement (3 GiB, unchanged); no other change there.

**Tests (structural, nothing timed)**: in `common/mod.rs` `#[cfg(test)]` — exclusivity: hold one `ArtifactScratch`, a second `try_lock` on the static mutex returns `WouldBlock`; drop order: create a scratch, populate a file, drop it, then the directory is gone and `try_lock` succeeds; sweep: a `camel-cli-scratch-<deadpid>` directory built from a real spawned-and-reaped child's PID is removed, the test's own live-PID directory and a legacy `.tmpXXXXXX` directory are kept.

## Affected crates / boundaries

`camel-cli` only — `crates/camel-cli/tests/**` plus two doc notes. No production code, no API surface, no other crates.

## Measurement

- Baseline (unbounded harness, cold build, `TMPDIR` on `/home/shared/tmp`, 2 s sampler): peak 7.06 GiB, exit 0 (`baseline-lane.log` / `peak.log`). A 1 s-sampler re-run on the same pre-change code is recorded alongside (`baseline-lane-1s.log` / `peak-1s.log`) so before/after use the same procedure.
- Budgets (ruling Q4): ext4 run (`TMPDIR=/tmp`, target dir roomier): TMPDIR peak ≤ 1 GiB. ntfs3 run (`TMPDIR=/home/shared/tmp`): green, total harness-owned bytes ≤ 8 GiB (`compiled_artifact` dominates). Evidence: sample at least every 1 s, max-of-samples recorded in the park — measurement, not test assertions.
- SIGKILL probe in the park: start `compile_command_test` under a dedicated probe TMPDIR, SIGKILL once a scratch dir exists there, then run `compiled_asset_manifest_test` (a migrated suite whose `ArtifactScratch::new()` fires the startup sweep) under the SAME probe TMPDIR, and show no `camel-cli-scratch-<deadpid>-*` remains and that TMPDIR's `du` is back within 100 MiB of its pre-run level.
- `CARGO_TARGET_DIR=/home/shared/tmp/cli-tmpdir-footprint/target` (existing, shared with the baseline), `SCCACHE_CACHE_SIZE=12G`; deleted at park. The two lane runs wait until missions 720 and 722 clear their gate sweeps.

## Risks / trade-offs

- Concurrent lane invocations hold ~0.6 GiB each — accepted by the ruling.
- A sweep racing an orphaned compile child may delete a scratch the child still writes into; the output is garbage and the space frees on close — accepted.
- Residue in an abandoned fresh TMPDIR is documented, not engineered — accepted.
