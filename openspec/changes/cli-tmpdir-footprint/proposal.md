# Proposal: cli-tmpdir-footprint

## Why

The `camel-cli` lane (`cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast`) peaks near 9 GiB in `TMPDIR`. On a 15 GiB root filesystem, `/tmp` went from 3.6 GiB free to 4 KiB in 8 s (bd rc-fzbew); `compile_command_test` / `compiled_artifact_test` failed with `os error 28`, and killed runs leaked 29 orphaned `/tmp/.tmpXXXXXX` dirs (~9 GiB). `compiled_artifact_test` is not the culprit — it caches 14 fixtures per process by design (~4.5 GiB), its existing guarded roomiest-fit root already steers and measures that cache; it stays untouched. The culprit is the four suites on bare `tempfile::tempdir()` — `compile_command_test`, `compile_asset_test`, `config_compile_parity`, `compiled_asset_manifest_test` — where each `camel compile` artifact embeds a full copy of the `camel` binary (~290 MB) and ~12 parallel test threads write gigabytes concurrently with no cleanup path on kill.

## What Changes

- One shared type in `crates/camel-cli/tests/common/mod.rs`: `ArtifactScratch { dir: TempDir, _guard: MutexGuard<'static, ()> }` — `dir` first so the directory is deleted before the guard is released; guard from a process-static `Mutex` with poison recovery (`PoisonError::into_inner`); directory names `camel-cli-scratch-<pid>-XXXX` under `temp_dir()`.
- Any test in the four suites that runs `camel compile` with an output path takes an `ArtifactScratch` for its whole body, whatever exit status it expects (rejection-path compiles included) — no compile classification by outcome.
- No cross-process lock: cargo runs test binaries one after another; concurrent lane invocations from different agents are accepted (each holds at most ~0.6 GiB).
- Once per process (`OnceLock`), a sweep removes `camel-cli-scratch-<pid>-*` directories only when the PID returns `ESRCH`; it never touches `.tmpXXXXXX`. Residue in an abandoned fresh TMPDIR belongs to whoever chose that TMPDIR: documented, not engineered around.
- `compiled_asset_roundtrip_test` gets a one-line change from first-fit to roomiest-fit in its local fixture root. `compiled_artifact_test` is untouched.
- No assertion is weakened; every compile still produces a real binary.

Excluded: floors, skip logic, cross-process locks, reaper liveness protocol, live-byte accounting. `.opencode/*`, `.github/*`, `flake.nix`, ADRs are untouched.

## Acceptance criteria

- The lane is green twice: `TMPDIR=/tmp` (ext4) and `TMPDIR=/home/shared/tmp` (ntfs3).
- ext4 TMPDIR peak ≤ 1 GiB (one serialised test at ~0.6 GiB plus small suites under 100 MiB; baseline was 7.06 GiB); ntfs3 green with total harness-owned bytes ≤ 8 GiB.
- SIGKILL probe: killing `compile_command_test` mid-compile leaves no `camel-cli-scratch-<deadpid>-*` after one further suite run, and TMPDIR `du` returns to within 100 MiB of its pre-run level.
- Structural tests for exclusivity (a second `try_lock` gets `WouldBlock` while one scratch exists) and drop order (after drop, the directory is gone and the lock is free); nothing timed.

## Risk budget

Acceptable: concurrent lane invocations hold ~0.6 GiB each; residue in an abandoned fresh TMPDIR is documented, not engineered. Out of bounds: weakening compile assertions, blanket `/tmp` cleanup, sleeps, floors/skip machinery.

Affected crates: `camel-cli` (tests + docs only). bd: rc-fzbew. Design simplified and blessed by e_opus ruling 2026-12-13 (`.opencode/fleet/inbox/reference/ruling-eopus-721-2026-12-13.md`).
