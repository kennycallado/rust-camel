# verus-pilot-replay-compaction Specification

## Purpose
TBD - created by archiving change verus-pilot-replay-compaction. Update Purpose after archive.
## Requirements
### Requirement: Isolated devShells.verus in flake.nix

`flake.nix` SHALL define a dedicated `devShells.verus` guarded with `pkgs.lib.optionalAttrs (verusSources ? ${system})` (preserving `eachDefaultSystem` evaluation on Darwin), pinned to Verus `0.2026.12.20.7c69201` (`verusVersion`), Rust `1.100.1` (`verusRustVersion`, with `rustc-dev` and `llvm-tools` extensions from locked `rust-overlay`), and Z3 `4.16.0` (`verusZ3Version`, matching locked `nixpkgs` `pkgs.z3.version`). The Verus binary derivation SHALL fetch the pinned release archive via `pkgs.fetchurl` using raw hex archive `sha256` for `x86_64-linux` (`eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365`) and `aarch64-linux` (`56a7e8e065e86b8fb0532f5543c7290061f8c86b0788d15df8b6a8b1f22bb8aa`), patch ELF interpreter and `RUNPATH` for NixOS against `${verusToolchain}/lib`, `${pkgs.stdenv.cc.cc.lib}/lib`, and `${pkgs.zlib}/lib`, keep `verus`, `cargo-verus`, `rust_verify`, `vstd.vir`, `libvstd.rlib`, `libverus_*.{rlib,so}`, and `version.json` co-located, and set `VERUS_Z3_PATH="${pkgs.z3}/bin/z3"`. `devShells.verus` SHALL supply native build tools needed to compile `camel-core` as a `verification/` dev-dependency (`mkShell`, `stdenv.cc`, `cmake`, `pkg-config`, etc. as needed), SHALL explicitly `unset RUSTC_WRAPPER` in `shellHook` (preventing nested `devShells.default` inheritance and `sccache` splitting), and SHALL isolate `CARGO_TARGET_DIR` away from workspace `./target` (using `verification/target` inside a checkout, ignored via `.gitignore`). `devShells.default`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, and `flake.lock` SHALL remain unchanged.

#### Scenario: Verus shell exposes pinned toolchain, verifier, and Z3 without sccache coupling

- **GIVEN** a feature worktree evaluated with `nix develop .#verus`
- **WHEN** the shell inspects `rustc --version`, `verus --version`, `cargo verus --help >/dev/null`, `cargo verus toolchain list`, `"$VERUS_Z3_PATH" --version`, and environment variables `RUSTC_WRAPPER` and `CARGO_TARGET_DIR`
- **THEN** `rustc` reports `1.100.1`, Verus reports `0.2026.12.20.7c69201`, and `"$VERUS_Z3_PATH"` reports `4.16.0`
- **AND** `RUSTC_WRAPPER` is unset and `CARGO_TARGET_DIR` resolves to `verification/target` rather than workspace `./target`

#### Scenario: Default devShell and flake.lock remain undisturbed

- **GIVEN** the repository after adding `devShells.verus`
- **WHEN** `git diff flake.lock` and `devShells.default` in `flake.nix` are inspected
- **THEN** `flake.lock` has zero diff
- **AND** `devShells.default`, `rustToolchain`, `fuzzNightly`, and `fuzzCargoShim` are unchanged

### Requirement: Workspace-excluded verification crate and unbounded Verus proofs

Root `Cargo.toml` SHALL list `"verification"` in `[workspace].exclude`, and zero workspace crates SHALL depend on `vstd` or contain `verus!` blocks. `verification/Cargo.toml` SHALL declare `publish = false`, `edition = "2024"`, `rust-version = "1.97"`, `[package.metadata.verus] verify = true`, `[dependencies] vstd = "=0.0.0-2026-12-20-0236"`, and `[dev-dependencies]` for `camel-core = { path = "../crates/camel-core", default-features = false }` and `proptest = "1"`, with a committed `verification/Cargo.lock` passing `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`. `verification/src/lib.rs` SHALL prove two unbounded Verus theorems over the extracted ADR-0018 lifecycle core with exec-to-spec refinement:
1. **Unbounded compaction replay-equivalence and domain invariant:** For arbitrary `entries: Seq<(u64, ModelEvent)>` with strictly ascending sequence numbers, `replay_log(compact_entries(entries)) == replay_log(entries)` on projected `(routes, statuses, recovered)` (excluding raw retained `events` and command-id dedup state) and `dom(routes) == dom(statuses) == recovered` holds inductively at every replay step.
2. **Live-versus-replay state and version parity:** `Remove` SHALL be modeled as terminal for a live aggregate generation (matching `persist_delete`; any subsequent command for that route requires `Register` to reset to `(Registered, 0)`). Parity SHALL be proved in two complementary theorems: (a) **single-step parity** from arbitrary `(state, version: u64)` (symbolically covering `u64::MAX` saturation across `apply_command`, `begin_start`, `confirm_start`, and `fail`, including idempotent no-ops returning empty events with zero version bump and two-phase start confirmation), where non-removing commands yield `Some((agg.state, agg.version))` and `Remove` emits `[RouteRemoved]` yielding `None`; and (b) **inductive multi-step parity** over arbitrary valid command sequences rooted at `register` (with `Remove` terminating a generation and `Register` starting a new generation at `(Registered, 0)`), matching `replay_log` on `(state, version)` and `None` after terminal `Remove`.

Proof and specification lines SHALL stay within the ADR-0107 Gate 4 budget (`<= 6:1` ratio of non-blank, non-comment proof+spec+contract lines against the actual modeled pure core — `399 LOC` across `replay.rs` 130 + `route_runtime.rs` 241 + `runtime_event.rs` 28 — and `<= 6:1` even against `replay.rs` alone at `130 LOC`, while transparently reporting the comparison against ADR-0107's pre-extraction `~60 LOC` / `~360 lines` estimate in `verification/README.md`) and SHALL pass all workspace `xtask` lints (`lint-unwrap`, `lint-unsafe-safety`, `lint-glob-imports`, `lint-secrets`, `lint-log-levels`, `lint-log-redaction`, `lint-publish-cycles`).

#### Scenario: Verus verifies both unbounded theorems with zero errors

- **GIVEN** the `verification/` crate inside `nix develop .#verus`
- **WHEN** `cargo verus verify --manifest-path verification/Cargo.toml` executes
- **THEN** verification exits 0 with `0 errors` and zero `rlimit` exhaustions
- **AND** both Theorem 1 (compaction replay-equivalence and domain invariant) and Theorem 2 (single-step arbitrary-`u64` parity covering `u64::MAX` saturation, plus inductive sequence parity from `register` with terminal `Remove` / re-`Register`, idempotent no-ops, two-phase start, and `fail`) are verified

#### Scenario: Workspace isolation and lockfile hygiene hold

- **GIVEN** the workspace after adding `verification/`
- **WHEN** `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml` and `bash scripts/gates-local.sh` execute
- **THEN** `cargo metadata --locked` exits 0 without modifying `verification/Cargo.lock`
- **AND** workspace `cargo clippy`, `lint-publish-cycles`, `lint-unwrap`, `lint-glob-imports`, and `gates-local.sh` pass with zero `vstd` dependencies in any workspace crate

### Requirement: Differential proptest oracle binding verified exec code to camel-core

`verification/tests/differential_oracle.rs` SHALL compile `verification`'s verified `exec` functions under Verus ghost-erasure and differentially test them against `camel_core::lifecycle_replay_core` (`apply_route_event`, `replay_step`, `replay_log`, `ReplayState`, `CompactCutoffs`, `compact_cutoffs`, `compact_entries`) and live `camel_core::RouteRuntimeAggregate` (`RouteLifecycleCommand`, `RouteRuntimeState`, `RuntimeEvent`) using `default-features = false`. The oracle SHALL execute at least `10,000` generated sequences covering both multi-route strictly-ascending compaction/replay logs and live aggregate command sequences (including idempotent no-ops, invalid transitions, two-phase start/confirm, `fail`, terminal `Remove` / re-`Register` generations, and single-step `from_snapshot(..., u64::MAX)` saturation checks), SHALL configure `FileFailurePersistence::Off`, SHALL use explicit non-glob imports, and SHALL introduce zero `.unwrap()` regressions.

#### Scenario: Differential oracle passes at least 10,000 cases under both toolchains

- **GIVEN** `verification/tests/differential_oracle.rs` with `ProptestConfig` configured for `>= 10,000` cases and `FileFailurePersistence::Off`
- **WHEN** `cargo test --manifest-path verification/Cargo.toml` executes in `devShells.verus` and in the standard workspace Rust toolchain
- **THEN** all differential property tests pass in both toolchains with zero divergences on `(routes, statuses, recovered)`, command verdicts, emitted events, states, or versions
- **AND** no `proptest-regressions/` files are written to the working tree

### Requirement: Non-blocking monthly CI leg and assurance report integration

`.github/workflows/assurance-monthly.yml` SHALL add a parallel `verus-proof` job pinned via workflow `env:` (`VERUS_VERSION`, `VERUS_RUST_VERSION`, `VERUS_Z3_VERSION`, `VERUS_X86_LINUX_SHA256`, `VERUS_VSTD_VERSION`) using `dtolnay/rust-toolchain` pinned to `VERUS_RUST_VERSION` with `components: rustc-dev, llvm-tools`. The job SHALL fail closed on infrastructure errors only: lockstep mismatch between `flake.nix`, workflow pins, `verification/Cargo.toml`, the unpacked Verus archive's `version.json` (toolchain + version), and the bundled `z3 --version` (ADR-0107 §4); lockfile drift via `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`; release archive SHA-256 mismatch; `./target` creation in the main checkout (`Cold-checkout assertion`); or missing evidence artifact upload. The job SHALL execute `cargo verus verify` and `cargo test` in a linked worktree (`CARGO_TARGET_DIR="$RUNNER_TEMP/verus-target"`), capture wall-clock durations, verified/error counts, exit codes, and failure excerpts into `art-verus-proof` (`verus-summary.txt`, `verus-verify.log`, `oracle-test.log`), and exit 0 on proof or oracle regressions (anti-obstruction policy). The `report` job SHALL depend on `verus-proof`, pass `VERUS_RESULT`, and `scripts/assurance-report-body.sh` SHALL render `| verus-proof |` after `| mutants-rotating |` (preserving `mutants-baseline-retry` directly after `mutants-baseline`), a `## Verus formal verification` section, and `INFRA_MISSING` detection for missing `art-verus-proof` evidence. Offline test scripts (`scripts/tests/assurance-report-body-test.sh` — updating `make_all_present`, per-scenario fixtures, `run_body_to`, and exact `INFRA_MISSING` expectations such as `"baseline rotating fuzz verus"` — and `scripts/tests/assurance-workflow-shape-test.sh`) SHALL cover the new job and report section. Verus SHALL NOT be added to `AGENTS.md ## QUALITY GATES` or `## COMPONENT LANES`.

#### Scenario: Proof or oracle failure produces issue evidence without failing the workflow

- **GIVEN** a `verus-proof` run where lockstep, lockfile, checksum, and cold-checkout checks pass, but `cargo verus verify` or `cargo test` exits non-zero
- **WHEN** the `verus-proof` and `report` jobs complete
- **THEN** `verus-proof` records the non-zero exit code and failure excerpt in `verus-summary.txt`, uploads `art-verus-proof`, and exits 0
- **AND** `scripts/assurance-report-body.sh` includes the Verus failure details under `## Verus formal verification` without marking `verus` in `INFRA_MISSING`

#### Scenario: Infrastructure drift or missing Verus artifact triggers an infra failure

- **GIVEN** either a pin mismatch between `flake.nix`, `.github/workflows/assurance-monthly.yml`, `verification/Cargo.toml`, the unpacked archive `version.json`, or `z3 --version`, a stale `verification/Cargo.lock`, a checksum mismatch, or a missing `art-verus-proof` artifact at report time
- **WHEN** the respective CI check or `scripts/assurance-report-body.sh` runs
- **THEN** the `verus-proof` infra step exits non-zero on drift/checksum/cold-checkout errors
- **AND** `scripts/assurance-report-body.sh` renders `MISSING VERUS SUMMARY (infra failure)` and appends `verus` to `INFRA_MISSING`

#### Scenario: Offline assurance test suites validate Verus report and workflow shape

- **GIVEN** updated `scripts/assurance-report-body.sh` and `.github/workflows/assurance-monthly.yml`
- **WHEN** `bash scripts/tests/assurance-report-body-test.sh` and `bash scripts/tests/assurance-workflow-shape-test.sh` run
- **THEN** both scripts exit 0 covering present, missing, and non-infra-finding Verus scenarios plus `verus-proof` workflow wiring

### Requirement: Pilot 1 Go/No-Go local evaluation and Gate 4 refactor drill

`verification/README.md` SHALL document local execution commands, version-pin lockstep instructions, transparent proof-to-code line-counting methodology, and the local Pilot 1 Go/No-Go evaluation table against ADR-0107's four gates: local verification wall-clock runtime (`<30s`), 3 consecutive local determinism runs (identical verified counts and zero `rlimit` exhaustions), differential oracle pass count (`>= 10,000` sequences), proof-to-code ratio (`<= 6:1`), and a concrete scripted contract-preserving refactor drill executed during implementation with its observed proof-repair iteration count (`<= 2` iterations). `verification/README.md` SHALL explicitly state that CI Gate 2 (3 consecutive `workflow_dispatch` runs on `ubuntu-latest`) executes after merge to `main` to finalize the Pilot 1 Go/No-Go verdict.

#### Scenario: Pilot 1 local scorecard and refactor drill are recorded reproducibly

- **GIVEN** the completed `verification/README.md`
- **WHEN** a reviewer audits Pilot 1 against ADR-0107 Go/No-Go criteria
- **THEN** `verification/README.md` contains measured local timings (`<30s`), 3-run determinism output, oracle case count (`>= 10,000`), exact proof-to-code ratio (`<= 6:1`) with its counting method, the concrete contract-preserving refactor diff/description with repair iteration count (`<= 2`), and the explicit note that CI Gate 2 runs on `main` post-merge

