# Tasks: fuzz-lock-refresh

## Fuzz workspace

### Task 1.1: Refresh the isolated fuzz lock and verify its final graph

**Files:**
- `fuzz/Cargo.lock` (modified)
- `fuzz/Cargo.toml` (modified only if a proven manifest constraint prevents resolution)

**Steps:**
1. Work in `/home/shared/rust-camel-worktrees/fuzz-lock-refresh`. Export `CARGO_TARGET_DIR=/home/shared/tmp/fuzz-lock-refresh/target` and `TMPDIR=/home/shared/tmp`. Keep at least 15 GiB free on `/home/shared`.
2. Read the blessed proposal and design. Read baseline evidence under `/home/shared/tmp/fuzz-lock-refresh/evidence/`. Save the root lock SHA-256 and reproduce the two failing fuzz checks before any edit.
3. Confirm `cargo +nightly --version` is the recorded pinned shim. When `IN_NIX_SHELL` is unset, wrap project commands in `nix develop -c`; never use stable cargo to rewrite the fuzz lock.
4. Run `cargo +nightly update --manifest-path fuzz/Cargo.toml -p serde_json --precise 1.0.157`, then `cargo +nightly update --manifest-path fuzz/Cargo.toml -p url --precise 2.5.9`. Save output and exit codes outside the repository in the evidence directory.
5. Inspect `git diff -- fuzz/Cargo.lock` and compare every package/version with the base lock. Explain required path-package reconciliation and each additional dependency change. Do not run a full update. If constraints block these commands, report the exact constraint before changing `fuzz/Cargo.toml`. Stop with `scope-stop` if any other file must change.
6. Save the updated fuzz-lock SHA-256. Run the two compile-sanity checks below. Confirm the lock SHA-256 did not change.
7. Run final fuzz/root locked metadata and audits after compilation. Save complete logs and exit codes. Extract exact advisory IDs, vulnerability counts, allowed-warning counts, serde_json/url versions, and unchanged root-lock hash.
8. Run `cargo fmt --check --all`. Do not run crate clippy for a lock-only change; no crate source was modified. If the fuzz manifest changes, run `cargo +nightly clippy --locked --manifest-path fuzz/Cargo.toml --bins -- -D warnings` and report any failure.
9. Report `git diff --stat dba8585edf7d26648ed5fa44a6b611909e58cfc5 --`, `git diff --numstat dba8585edf7d26648ed5fa44a6b611909e58cfc5 -- fuzz/Cargo.lock`, package additions/removals/updates, disk space, all command results, and any compile limitation. Do not edit blessed artifacts or checkboxes; the conductor records review and progress.

**Tests:**

These are command-based regression checks, not new Rust test functions. Execute the specified checks; do not add source or test files.

- `fuzz_locked_metadata`: Arrange the base fuzz lock, then the updated lock. Act with `cargo +nightly metadata --locked --format-version 1 --manifest-path fuzz/Cargo.toml`. Assert the base exits 101 with the recorded lock-update error and the final lock exits 0. Expected: fail before, pass after.
- `fuzz_audit`: Arrange the base lock, then the final lock after compilation. Act with `cargo audit --file fuzz/Cargo.lock`. Assert the base exits 1 with four vulnerabilities: RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659, and RUSTSEC-2026-0592; assert the final audit exits 0 with zero vulnerabilities. Record all allowed warnings before and after (baseline eight). Expected: fail before, pass after; existing allowed warnings are permitted.
- `root_locked_metadata`: Arrange unchanged root `Cargo.lock`. Act with `cargo metadata --locked --format-version 1`. Assert exit 0 and unchanged root-lock SHA-256. Expected: pass before and after.
- `root_audit`: Arrange unchanged root lock and audit configuration. Act with `cargo audit`. Assert exit 0; record allowed warnings and any difference from the baseline eleven. Expected: pass before and after.
- `fuzz_bins_compile`: Arrange the updated lock and pinned nightly. Act with `cargo +nightly check --locked --manifest-path fuzz/Cargo.toml --bins`. Assert exit 0. Only a demonstrated tooling/environment blocker may be reported as limited verification with its exact error; a compilation regression caused by the refreshed graph blocks acceptance. Expected: attempted after update; no lock mutation.
- `fuzz_instrumented_compile`: Arrange the updated lock and available cargo-fuzz. Act with `cargo +nightly fuzz check` from the worktree root. Assert exit 0. Only a demonstrated tooling/environment blocker may be reported as limited verification with its exact error; a compilation regression caused by the refreshed graph blocks acceptance. Expected: attempted after update; no lock mutation.
- `scope_and_versions`: Arrange final working tree. Act with `git diff --name-only dba8585edf7d26648ed5fa44a6b611909e58cfc5 --`, `git ls-files --others --exclude-standard`, `git diff --numstat dba8585edf7d26648ed5fa44a6b611909e58cfc5 -- fuzz/Cargo.lock`, and package/version comparison against `git show dba8585ed:fuzz/Cargo.lock`. Assert both tracked and non-ignored untracked lists contain only `fuzz/Cargo.lock`, conditionally justified `fuzz/Cargo.toml`, or files under `openspec/changes/fuzz-lock-refresh/`; serde_json is 1.0.157, url is 2.5.9, root-lock SHA-256 is unchanged, and no package downgrade is unexplained. Expected: target versions fail before and pass after.
- `format`: Arrange final worktree. Act with `cargo fmt --check --all`. Assert exit 0. Expected: pass before and after.

**Acceptance:**
- Fuzz locked metadata and audit exit 0 on the final reviewed lock.
- All four baseline vulnerability IDs disappear; allowed warnings are counted and reported.
- Root locked metadata and audit exit 0; root `Cargo.lock` remains byte-identical.
- Both compile checks pass or have a demonstrated tooling/environment limitation, with exact results and unchanged fuzz-lock SHA-256. Graph-induced compilation failures block completion.
- Only permitted files change; every lock package delta has an explanation.
- Formatting passes and free space stays above 15 GiB.
- The conductor subsequently runs the gate selection defined in design.md, enumerates N/A gates, validates OpenSpec, and obtains holistic review before parking. For a lock-only diff, explicitly use `GATES_SKIP="" GATES_LANES=local GATES_ONLY="fmt check lint-gates-lanes lanes" bash scripts/gates-local.sh`; require recorded passes for formatting and the harness, and a lane-detection result even when zero crates apply. For a manifest diff, explicitly use `GATES_SKIP="lint-commits doc-guide-test" GATES_LANES=local GATES_ONLY="" bash scripts/gates-local.sh` plus the separate required commands. These controls prevent inherited environment overrides from bypassing verification.

- [x] 1.1
