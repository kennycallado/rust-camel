# Proposal: verus-pilot-replay-compaction

Tracking issue: bd `rc-cp3ds.4` (parent epic `rc-cp3ds`, Verus Pilot 1 under ADR-0107, following `rc-cp3ds.3` / ADR-0018 amendment).

## Why

Unit tests and property checks validate finite traces of route lifecycle persistence, but cannot prove unbounded invariants across arbitrary event logs or command sequences. With `rc-cp3ds.3` landed, `camel-core` now exposes a ~60 LOC pure synchronous replay and compaction core (`camel_core::lifecycle_replay_core`) shared by `RouteRuntimeAggregate`, `InMemoryRuntimeStore`, and `RedbRuntimeEventJournal::compact`.

ADR-0107 requires a timeboxed, falsifiable Verus Pilot 1 to prove unbounded compaction equivalence and live-versus-replay parity in a workspace-excluded crate without coupling publishable crates to `vstd`, splitting `sccache` keys, or turning solver proofs into blocking PR or autopilot gates.

## What Changes

Affected workspace crates: none directly (`camel-core` is consumed read-only via `default-features = false`; `scripts/xtask` is touched only if Verus macro expansion requires allowlisting `vstd::prelude::*` in `lint-glob-imports`).

Included:
- Add an isolated `devShells.verus` in `flake.nix` pinning Verus `0.2026.12.20.7c69201`, Rust `1.100.1` (`rustc-dev`, `llvm-tools`), and Z3 `4.16.0`, leaving `devShells.default`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, `sccache`, and `flake.lock` untouched.
- Add `"verification"` to root `Cargo.toml` `[workspace].exclude` and `/verification/target/` to `.gitignore`.
- Create workspace-excluded `verification/` (`publish = false`, committed `verification/Cargo.lock`, `vstd = "=0.0.0-2026-12-20-0236"`) containing the verified pure lifecycle model and unbounded Verus proofs for compaction replay-equivalence, domain invariance, and live-versus-replay parity within the ADR-0107 `<= 6:1` proof-to-code budget.
- Add `verification/tests/differential_oracle.rs`, compiling verified `exec` functions under ghost-erasure and testing `>= 10,000` generated sequences against `camel_core::lifecycle_replay_core` and `RouteRuntimeAggregate`.
- Wire a non-blocking `verus-proof` job into `.github/workflows/assurance-monthly.yml`, integrate it into `scripts/assurance-report-body.sh`, and update `scripts/tests/assurance-report-body-test.sh` and `scripts/tests/assurance-workflow-shape-test.sh`.
- Record local Go/No-Go evaluation evidence and the Gate 4 contract-preserving refactor drill in `verification/README.md`.

Excluded:
- Inline `verus!` blocks or `vstd` dependencies in any workspace crate.
- Adding Verus to `AGENTS.md ## QUALITY GATES` or `## COMPONENT LANES`.
- Updating `flake.lock` or modifying `camel-core` production behavior.
- Pilot 2 targets (`TxPhase`, Trailer v2) and CI-side Gate 2 `workflow_dispatch` runs (executed after merge to `main`).

## Acceptance criteria

- `nix develop .#verus -c cargo verus verify --manifest-path verification/Cargo.toml` verifies both theorems in `<30s` across 3 consecutive local runs with identical verified counts and zero `rlimit` exhaustion, staying within `<= 6:1` proof-to-code ratio.
- `cargo test --manifest-path verification/Cargo.toml` passes `>= 10,000` differential oracle sequences in both `devShells.verus` and the standard toolchain.
- `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml` exits 0; workspace `scripts/gates-local.sh` and offline assurance test scripts pass cleanly.
- `.github/workflows/assurance-monthly.yml` runs `verus-proof` non-blockingly with lockstep, lockfile-drift, checksum, and cold-checkout checks, feeding `art-verus-proof` into `scripts/assurance-report-body.sh`.
- `verification/README.md` records all local Go/No-Go metrics, the Gate 4 refactor drill (`<= 2` repair iterations), and the post-merge CI Gate 2 plan.

## Risk budget

Acceptable: adding isolated Nix shell packaging, a workspace-excluded `verification/` crate, and non-blocking monthly CI/report plumbing.

Out of bounds: modifying `devShells.default` or `flake.lock`, adding `vstd` to workspace crates, weakening `xtask` lints or `assurance-monthly` anti-obstruction rules, or building in the main checkout.
