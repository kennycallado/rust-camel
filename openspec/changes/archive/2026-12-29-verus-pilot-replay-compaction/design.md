# Design: verus-pilot-replay-compaction

## Approach

Implement ADR-0107 Pilot 1 as an isolated crate (`verification/`) backed by `devShells.verus` and a non-blocking monthly CI job. Formal models target the ADR-0018 pure synchronous lifecycle core (`rc-cp3ds.3`), keeping Tokio/Tower shells, adapters, and publishable crates untouched (ADR-0001, ADR-0002, ADR-0003, ADR-0045, ADR-0055, ADR-0107).

### 1. Isolated `devShells.verus` (`flake.nix`)

Pin `verusVersion = "0.2026.12.20.7c69201"`, `verusRustVersion = "1.100.1"`, and `verusZ3Version = "4.16.0"`. Build `verusToolchain` via `pkgs.rust-bin.stable.${verusRustVersion}.default.override { extensions = [ "rustc-dev" "llvm-tools" ]; }`, separate from `rustToolchain` and `fuzzNightly`.

Fetch the release archive via `pkgs.fetchurl { url = ...; sha256 = "..."; }` (raw 64-hex digest, single-sourced with CI `VERUS_X86_LINUX_SHA256`, avoiding NAR mismatch) keyed by `verusSources` (`x86_64-linux`: `eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365`; `aarch64-linux`: `56a7e8e065e86b8fb0532f5543c7290061f8c86b0788d15df8b6a8b1f22bb8aa`). Guard `devShells.verus` with `pkgs.lib.optionalAttrs (verusSources ? ${system})` so `eachDefaultSystem` evaluates on Darwin. Unpack with `pkgs.unzip` in `pkgs.stdenv.mkDerivation` and patch ELF interpreter/`RUNPATH` (`autoPatchelfHook`/`patchelf` against `${verusToolchain}/lib`, `${pkgs.stdenv.cc.cc.lib}/lib`, `${pkgs.zlib}/lib`). Co-locate `verus`, `cargo-verus`, `rust_verify`, `vstd.vir`, `libvstd.rlib`, `libverus_*.{rlib,so}`, and `version.json` under `$out/libexec/verus`, exposing wrappers in `$out/bin/{verus,cargo-verus}`. Assert `pkgs.z3.version == verusZ3Version` and export `VERUS_Z3_PATH = "${pkgs.z3}/bin/z3"`.

`devShells.verus` uses `pkgs.mkShell` with native build tools needed to compile `camel-core` (`stdenv.cc`, `cmake`, `pkg-config`, etc. as needed on NixOS), runs `unset RUSTC_WRAPPER` in `shellHook` (preventing nested `devShells.default` inheritance and `sccache` splitting), and isolates `CARGO_TARGET_DIR` to `$PWD/verification/target` when `verification/Cargo.toml` exists (else `$HOME/.cache/rust-camel-verus-target`). Add `/verification/target/` to `.gitignore`; keeping a `target` path component ensures repo-root `xtask` walkers skip artifacts. `devShells.default` and `flake.lock` stay untouched.

### 2. Workspace-excluded `verification/` crate & proofs

Exclude `"verification"` in root `Cargo.toml`. `verification/Cargo.toml` sets `publish = false`, `edition = "2024"`, `rust-version = "1.97"`, `[package.metadata.verus] verify = true`, `[dependencies] vstd = "=0.0.0-2026-12-20-0236"`, and `[dev-dependencies]` `camel-core = { path = "../crates/camel-core", default-features = false }` + `proptest = "1"`, with committed `verification/Cargo.lock`.

`verification/src/lib.rs` defines integer-tagged pure types (`RouteId = u64`, `ErrorTag = u64`, 7-variant `ModelState`, 7-variant `ModelCommand`, 9-variant `ModelEvent`, `ModelAggregate`, `ModelReplayState`, `ModelCompactCutoffs`) and verified `exec` functions mirroring `camel-core`. Prove two unbounded Verus theorems with exec-to-spec refinement:
1. **Compaction equivalence & domain invariant:** For arbitrary `entries: Seq<(u64, ModelEvent)>` with strictly ascending `seq`, `spec_replay_log(spec_compact_entries(entries)) == spec_replay_log(entries)` on `(routes, statuses, recovered)` (excluding raw `events` and dedup state), and `routes.dom() =~= statuses.dom() && routes.dom() =~= recovered` holds inductively.
2. **Live-vs-replay parity:** `Remove` is terminal for a live aggregate generation (matching `persist_delete`; subsequent commands require `Register` to reset to `(Registered, 0)`). Prove both (a) **single-step** parity from arbitrary `(state, version: u64)` (symbolically proving `u64::MAX` saturation across `apply_command`, `begin_start`, `confirm_start`, `fail`, idempotent zero-bump no-ops, two-phase start/confirm, and terminal `Remove` -> `None`), and (b) **inductive** parity over valid sequences from `register`.

Stay within ADR-0107 Gate 4 (`<= 6:1` proof+spec+contract ratio measured against the actual modeled pure core — `399 LOC` across `replay.rs` 130 + `route_runtime.rs` 241 + `runtime_event.rs` 28 — and `<= 6:1` even against `replay.rs` alone at `130 LOC`), documenting the counting script and transparently reporting the comparison against ADR-0107's pre-extraction `~60 LOC` / `~360 lines` estimate in `verification/README.md`.

### 3. Differential `proptest` oracle

`verification/tests/differential_oracle.rs` imports ungated `camel-core` exports (`camel_core::lifecycle_replay_core::{CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries, replay_log, replay_step}` and `camel_core::{RouteLifecycleCommand, RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent}`). Under ghost-erasure, it compares `camel_verification` `exec` code against `camel-core` across `>= 10,000` multi-route compaction/replay logs, `>= 10,000` live-command sequences (with terminal `Remove`/re-`Register` generations), and single-step `from_snapshot(..., u64::MAX)` checks (`FileFailurePersistence::Off`, explicit non-glob imports, zero `.unwrap()` regressions).

### 4. Non-blocking monthly CI & offline report tests

Add parallel `verus-proof` job in `.github/workflows/assurance-monthly.yml` with `env:` pins (`VERUS_VERSION`, `VERUS_RUST_VERSION`, `VERUS_Z3_VERSION`, `VERUS_X86_LINUX_SHA256`, `VERUS_VSTD_VERSION`) and `dtolnay/rust-toolchain` pinned to `VERUS_RUST_VERSION` with `components: rustc-dev, llvm-tools`:
- **Infra gates (fail job):** lockstep across `flake.nix`, workflow pins, `verification/Cargo.toml`, unpacked `version.json` (toolchain + version), and bundled `z3 --version` (ADR-0107 §4); `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`; `.zip` SHA-256 verification (cached without matrix keys); linked worktree (`CARGO_TARGET_DIR="$RUNNER_TEMP/verus-target"`) + `Cold-checkout assertion`; `if-no-files-found: error` upload of `art-verus-proof`.
- **Findings (exit 0, anti-obstruction):** run `cargo verus verify` and `cargo test` in the worktree, recording timings, verified/error counts, exit codes, and excerpts in `verus-summary.txt`.

Wire `verus-proof` into `report` (`needs:`, `VERUS_RESULT`) and `scripts/assurance-report-body.sh` (place `| verus-proof |` after `| mutants-rotating |` to preserve `mutants-baseline-retry` adjacency, add `## Verus formal verification`, flag missing `verus` in `INFRA_MISSING`). Update `scripts/tests/assurance-report-body-test.sh` (`make_all_present`, per-scenario fixtures, `run_body_to`, exact `INFRA_MISSING` strings e.g. `"baseline rotating fuzz verus"`) and `scripts/tests/assurance-workflow-shape-test.sh` (both run in `ci.yml`).

### 5. Boundaries, `xtask` lints, & Go/No-Go record

- **Publishability & lanes (ADR-0055/0064/0069/0107):** Excluded `verification/` leaves `gates-local.sh`, `lint-publish-cycles`, `lint-missing-docs-ratchet`, and `## COMPONENT LANES` untouched. Verus never enters `## QUALITY GATES`.
- **Repo-root `xtask` walkers (ADR-0091):** `lint-{unwrap,unsafe-safety,glob-imports,log-levels,log-redaction,secrets}` scan `verification/src/lib.rs`: zero `.unwrap()`/`.expect()`/`unsafe`; prefer explicit `vstd` imports (allowlist `"vstd::prelude::*"` in `scripts/xtask/src/main.rs` only if Verus macro expansion requires it).
- **Local scorecard:** `verification/README.md` records local runtime (`<30s`), 3-run determinism, oracle count (`>= 10,000`), proof-to-code ratio (`<= 6:1`), scripted contract-preserving refactor drill (`<= 2` repairs), and post-merge CI Gate 2 (`3x workflow_dispatch`).

## Affected crates

- Workspace crates: none (optional `GLOB_IMPORT_ALLOW_LIST` entry in `scripts/xtask` only if required).
- Excluded crate: `verification/` (`camel-verification`, `publish = false`).
- Tooling & CI: `flake.nix`, `Cargo.toml`, `.gitignore`, `.github/workflows/assurance-monthly.yml`, `scripts/assurance-report-body.sh`, `scripts/tests/assurance-{report-body,workflow-shape}-test.sh`.
