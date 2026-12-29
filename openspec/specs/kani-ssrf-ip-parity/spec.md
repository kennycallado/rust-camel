# kani-ssrf-ip-parity Specification

## Purpose
TBD - created by archiving change kani-ssrf-ip-parity. Update Purpose after archive.
## Requirements
### Requirement: Single-source IPv4 SSRF classification in camel-api

`crates/camel-api/src/ssrf.rs` SHALL extract a private `fn is_ssrf_blocked_v4(v4: &std::net::Ipv4Addr) -> bool` holding the single canonical IPv4 SSRF block predicate (RFC 1918 private, loopback `127.0.0.0/8`, link-local `169.254.0.0/16`, broadcast `255.255.255.255`, multicast `224.0.0.0/4`, unspecified `0.0.0.0`, `0.0.0.0/8`, CGN `100.64.0.0/10`, benchmark `198.18.0.0/15`, and reserved future-use `240.0.0.0/4`). `is_ssrf_blocked_ip` SHALL delegate `IpAddr::V4(v4)` to `is_ssrf_blocked_v4(v4)` and IPv4-mapped IPv6 addresses to `v6.to_ipv4_mapped().is_some_and(|v4| is_ssrf_blocked_v4(&v4))`, and `nat64_embedded_blocked(v6)` SHALL call `is_ssrf_blocked_v4(&v4)` directly. The refactor SHALL preserve exact existing classification behavior for every IPv4 and IPv6 address, keep the public `camel_api::ssrf` API unchanged, and introduce zero production `.unwrap()`/`.expect()` calls and zero `unsafe` blocks.

#### Scenario: IPv4, IPv4-mapped IPv6, and NAT64 WKP share one IPv4 predicate without behavior change

- **GIVEN** `crates/camel-api/src/ssrf.rs` refactored to use private `is_ssrf_blocked_v4`
- **WHEN** `cargo test -p camel-api` and workspace `lint-unwrap` / `lint-unsafe-safety` execute
- **THEN** all `IpAddr::V4`, `::ffff:0:0/96`, and `64:ff9b::/96` unit tests pass with unchanged blocking verdicts
- **AND** no duplicated inline IPv4 block predicate remains in `is_ssrf_blocked_ip` or `nat64_embedded_blocked`

### Requirement: Workspace cfg(kani) lint config and exhaustive Kani SSRF bitvector harnesses

Root `Cargo.toml` SHALL declare `unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }` under `[workspace.lints.rust]` so `cargo clippy --workspace --all-features --all-targets -- -D warnings` stays warning-free while `crates/camel-api/Cargo.toml` retains `[lints] workspace = true` (ADR-0107 §2). `crates/camel-api/src/ssrf.rs` SHALL declare an out-of-line `#[cfg(kani)] #[path = "ssrf_kani.rs"] mod kani_proofs;` module (keeping `cargo-mutants` baseline runs on `crates/camel-api/src/ssrf.rs` free of uncompiled Kani mutants without `#[mutants::skip]`), placing `spec_blocked_v4` and the 4 harnesses in `crates/camel-api/src/ssrf_kani.rs` with zero new crate dependencies, explicit non-glob imports, zero `.unwrap()`/`.expect()` calls, zero `unsafe` blocks, and zero constructors on sealed types (ADR-0061 Rule 8). `kani_proofs` SHALL contain 4 exhaustive `#[kani::proof]` bitvector harnesses verified via `cargo kani -p camel-api` (recording per-harness CBMC timing, targeting `<1s` per harness):
1. `kani_ipv4_mapped_parity`: proves over all `2^32` IPv4 inputs that `is_ssrf_blocked_ip(&IpAddr::V6(v4.to_ipv6_mapped())) == is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
2. `kani_nat64_wkp_parity`: proves over all `2^32` IPv4 inputs embedded in RFC 6052 `64:ff9b::/96` that `is_ssrf_blocked_ip(&IpAddr::V6(nat64)) == is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
3. `kani_ipv4_blocked_spec_equivalence`: proves over all `2^32` IPv4 inputs both panic-freedom and exact equivalence between `is_ssrf_blocked_ip(&IpAddr::V4(v4))` and an independent pure bitmask RFC specification covering `0.0.0.0/8`, `10.0.0.0/8`, `100.64.0.0/10`, `127.0.0.0/8`, `169.254.0.0/16`, `172.16.0.0/12`, `192.168.0.0/16`, `198.18.0.0/15`, `224.0.0.0/4`, and `240.0.0.0/4`.
4. `kani_ipv6_blocked_ranges_and_parity`: proves over all `2^128` IPv6 inputs panic-freedom and exact equivalence between `is_ssrf_blocked_ip(&IpAddr::V6(v6))` and an independent bit-range specification covering `::/128`, `::1/128`, `ff00::/8`, `fc00::/7`, `fe80::/10`, `fec0::/10`, `2002::/16`, `2001::/32`, plus exact IPv4 parity for `::ffff:0:0/96` and `64:ff9b::/96`.

#### Scenario: Kani exhaustively verifies all four SSRF bitvector harnesses

- **GIVEN** `crates/camel-api/src/ssrf.rs` and `crates/camel-api/src/ssrf_kani.rs` inside `nix develop .#kani`
- **WHEN** `cargo kani -p camel-api` executes
- **THEN** all 4 harnesses (`kani_ipv4_mapped_parity`, `kani_nat64_wkp_parity`, `kani_ipv4_blocked_spec_equivalence`, and `kani_ipv6_blocked_ranges_and_parity`) pass with zero verification failures and zero panics
- **AND** per-harness CBMC verification time is recorded (`<1s` target per harness)

#### Scenario: Standard workspace clippy, xtask lints, and cargo-mutants stay clean with cfg(kani) harnesses

- **GIVEN** root `Cargo.toml` with `unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }` and out-of-line `#[cfg(kani)] #[path = "ssrf_kani.rs"] mod kani_proofs;` in `crates/camel-api/src/ssrf.rs`
- **WHEN** `bash scripts/gates-local.sh` and `cargo mutants --no-config --file crates/camel-api/src/ssrf.rs --list` execute in the standard workspace shell
- **THEN** `cargo clippy`, `lint-unwrap`, `lint-glob-imports`, `lint-unsafe-safety`, and `camel-api`'s local integration lane pass with zero warnings and zero new crate dependencies
- **AND** `cargo mutants --list` emits zero mutants from `ssrf_kani.rs`

### Requirement: Isolated devShells.kani in flake.nix

`flake.nix` SHALL define a dedicated `devShells.kani` guarded with `pkgs.lib.optionalAttrs (kaniSources ? ${system})` (preserving `eachDefaultSystem` evaluation on Darwin), pinned to `kaniVersion = "0.68.0"` and `kaniRustDate = "2026-08-21"`, with `kaniToolchain` built from locked `rust-overlay` `pkgs.rust-bin.nightly.${kaniRustDate}.default.override { extensions = [ "llvm-tools" "rustc-dev" "rust-src" "rustfmt" ]; }`. `kaniSources` SHALL fetch from `https://github.com/model-checking/kani/releases/download/kani-${kaniVersion}/kani-${kaniVersion}-{x86_64,aarch64}-unknown-linux-gnu.tar.gz` and pin raw 64-hex archive `sha256` digests for `x86_64-linux` (`32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3`) and `aarch64-linux` (`0042d2688bf1550270def4a79c96aaeea138631818cb4ab5480120f2d51a942c`). `kaniBin` SHALL unpack the verified `kani-0.68.0` tarball (`bin/`, `lib/`, `library/`, `no_core/`, `playback/`, `scripts/`, `rust-toolchain-version`, `rustc-version`, `license-notes.txt`) into `$out/libexec/kani/` with `dontStrip = true`, patch ELF binaries and shared libraries via `autoPatchelfHook` against `kaniToolchain`, `pkgs.stdenv.cc.cc.lib`, and `pkgs.zlib` with `appendRunpaths = [ "${kaniToolchain}/lib" ]`, create the symlink `$out/libexec/kani/toolchain -> ${kaniToolchain}` (required by `kani-driver` and `kani-compiler`), and wrap `$out/libexec/kani/bin/kani-driver` into `$out/bin/cargo-kani` (`--argv0 cargo-kani`) and `$out/bin/kani` (`--argv0 kani`) with `--prefix PATH : "$out/libexec/kani/bin"` so Kani uses its bundled `cbmc` (`6.11.0`), `goto-*`, and `kissat` (`4.0.1`) binaries without solver-version mismatch warnings. `devShells.kani`'s `shellHook` SHALL explicitly `unset RUSTC_WRAPPER` and set `CARGO_TARGET_DIR="$HOME/.cache/rust-camel-kani-target"`. `devShells.default`, `devShells.verus`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, `sccache`, and `flake.lock` SHALL remain untouched.

#### Scenario: Kani shell exposes pinned toolchain and driver without sccache coupling

- **GIVEN** a feature worktree evaluated with `nix develop .#kani`
- **WHEN** the shell inspects `rustc --version`, `cargo kani --version`, `kani --version`, bundled `libexec/kani/bin/cbmc --version`, `cargo kani -p camel-api`, `RUSTC_WRAPPER`, and `CARGO_TARGET_DIR`
- **THEN** `rustc` reports `nightly-2026-08-21` (`1.100.0-nightly`), `cargo kani --version` reports `0.68.0`, bundled `libexec/kani/bin/cbmc --version` reports `6.11.0`, and `cargo kani -p camel-api` completes with no CBMC mismatch warning
- **AND** `RUSTC_WRAPPER` is unset and `CARGO_TARGET_DIR` resolves to `$HOME/.cache/rust-camel-kani-target` rather than workspace `./target`

#### Scenario: Default and Verus devShells and flake.lock remain undisturbed

- **GIVEN** the repository after adding `devShells.kani`
- **WHEN** `git diff flake.lock` and `flake.nix` are inspected
- **THEN** `flake.lock` has zero diff
- **AND** `devShells.default`, `devShells.verus`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, and `sccache` configuration are unchanged

### Requirement: Non-blocking monthly CI kani-proof leg and assurance report integration

`.github/workflows/assurance-monthly.yml` SHALL add a parallel `kani-proof` job pinned via workflow `env:` (`KANI_VERSION: "0.68.0"`, `KANI_RUST_TOOLCHAIN: "nightly-2026-08-21"`, `KANI_X86_LINUX_SHA256: "32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3"`) using `dtolnay/rust-toolchain` pinned to `KANI_RUST_TOOLCHAIN` with `components: llvm-tools, rustc-dev, rust-src, rustfmt` (and `cache-targets: false` whenever `Swatinem/rust-cache` is used). The job SHALL fail closed on infrastructure errors only: lockstep mismatch between `flake.nix` (`kaniVersion`, `kaniRustDate`, `kaniSources.x86_64-linux.sha256`) and workflow `env:` pins; release tarball SHA-256 mismatch (`sha256sum -c`, cached without matrix keys); unpacked `rust-toolchain-version`, exact `$(rustc --version)` vs unpacked `rustc-version`, or `cargo kani --version` mismatch; `./target` creation in the main checkout (`Cold-checkout assertion`); or missing `art-kani-proof` artifact upload (`if: always()`, `if-no-files-found: error`). The job SHALL symlink `$RUNNER_TEMP/kani-bin/toolchain` to `$(rustc --print sysroot)` and expose `cargo-kani`/`kani` symlinks to `kani-driver` in `$RUNNER_TEMP/kani-bin/bin`, execute `CARGO_TARGET_DIR="$RUNNER_TEMP/kani-target" cargo kani -p camel-api` in a linked worktree (`$RUNNER_TEMP/kani-wt`) with `set -e`-safe anti-obstruction guards that always write `kani-summary.txt` (status, versions, exit code, wall-clock seconds, summary/timings, failure excerpt) and `kani-verify.log`, upload `art-kani-proof`, and exit 0 on proof findings. The `report` job SHALL depend on `kani-proof` and pass `KANI_RESULT: ${{ needs.kani-proof.result }}`. `scripts/assurance-report-body.sh` SHALL render `| kani-proof |` directly after `| verus-proof |`, render `## Kani bounded model checking` (emitting `MISSING KANI SUMMARY (infra failure)` when absent), append `kani` to `INFRA_MISSING` when `art-kani-proof`/`kani-summary.txt` is missing, and emit `KANIF` in `OUT_ENV`. `scripts/tests/assurance-report-body-test.sh` and `scripts/tests/assurance-workflow-shape-test.sh` (including `rust-toolchain-version` and `rustc-version` assertions in `check_kani_proof_job`) SHALL be updated to validate present, missing, non-infra-finding, table-placement, and workflow-shape Kani scenarios. Kani SHALL NOT be added to `AGENTS.md ## QUALITY GATES` or `AGENTS.md ## COMPONENT LANES`.

#### Scenario: Kani proof finding produces issue evidence without failing the workflow

- **GIVEN** a `kani-proof` run where lockstep, checksum, `rust-toolchain-version`, `rustc-version`, and cold-checkout checks pass, but `cargo kani -p camel-api` exits non-zero
- **WHEN** the `kani-proof` and `report` jobs complete
- **THEN** `kani-proof` writes `status=FAIL`, the non-zero exit code, and the failure excerpt to `kani-summary.txt`, uploads `art-kani-proof`, and exits 0
- **AND** `scripts/assurance-report-body.sh` renders the Kani failure details under `## Kani bounded model checking` without adding `kani` to `INFRA_MISSING`

#### Scenario: Infrastructure drift or missing Kani artifact triggers an infra failure

- **GIVEN** either a pin mismatch between `flake.nix`, `.github/workflows/assurance-monthly.yml`, and the unpacked tarball's `rust-toolchain-version` / `rustc-version` / `cargo kani --version`, a tarball SHA-256 mismatch, a `./target` directory in the main checkout, or a missing `art-kani-proof` artifact at report time
- **WHEN** the respective CI check or `scripts/assurance-report-body.sh` runs
- **THEN** the `kani-proof` infra step exits non-zero on drift, checksum, or cold-checkout errors
- **AND** `scripts/assurance-report-body.sh` renders `MISSING KANI SUMMARY (infra failure)` and appends `kani` to `INFRA_MISSING`

#### Scenario: Offline assurance test suites validate Kani report and workflow shape

- **GIVEN** updated `scripts/assurance-report-body.sh` and `.github/workflows/assurance-monthly.yml`
- **WHEN** `bash scripts/tests/assurance-report-body-test.sh` and `bash scripts/tests/assurance-workflow-shape-test.sh` run
- **THEN** both scripts exit 0 covering present, missing, non-infra-finding, and row-placement Kani scenarios plus `kani-proof` workflow wiring

