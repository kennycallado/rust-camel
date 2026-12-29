# Proposal: kani-ssrf-ip-parity

Tracking issue: bd `rc-cp3ds.6` (Stage 0b-b of `rc-cp3ds.2`, parent epic `rc-cp3ds`, per ADR-0107).

## Why

`crates/camel-api/src/ssrf.rs` defines the canonical SSRF IP blocklist (`is_ssrf_blocked_ip`) shared by every outbound HTTP client in the workspace. Today, the IPv4 block predicate is duplicated inline between `IpAddr::V4(v4)` and the `v6.to_ipv4_mapped()` branch, creating a drift hazard where a future rule change can update one path and silently leave a DNS-rebinding bypass in the other.

Unit tests sample concrete addresses, but sampling cannot prove exhaustive bitvector parity across all `2^32` IPv4 addresses or all `2^128` IPv6 addresses. ADR-0107 assigns Kani to bounded bitvector verification and panic-freedom on unmodified Rust code in `camel-api`'s `ssrf.rs`, isolated from `devShells.default`, `sccache`, and blocking PR or autopilot gates.

## What Changes

Affected workspace crates: `camel-api` (`crates/camel-api/src/ssrf.rs`, `crates/camel-api/src/ssrf_kani.rs`), root `Cargo.toml` (`[workspace.lints.rust]`).

Included:
- Refactor `crates/camel-api/src/ssrf.rs` to extract a private single-source `fn is_ssrf_blocked_v4(v4: &std::net::Ipv4Addr) -> bool` shared by `IpAddr::V4(v4)`, `v6.to_ipv4_mapped().is_some_and(|v4| is_ssrf_blocked_v4(&v4))`, and `nat64_embedded_blocked(v6)` with zero behavior change, zero production `.unwrap()`, and zero `unsafe`.
- Add `unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }` under root `Cargo.toml` `[workspace.lints.rust]` so `cargo clippy --workspace --all-features --all-targets -- -D warnings` stays clean (ADR-0107 §2).
- Declare out-of-line `#[cfg(kani)] #[path = "ssrf_kani.rs"] mod kani_proofs;` in `crates/camel-api/src/ssrf.rs` (matching `camel-api`'s existing `#[path]` idiom so `cargo-mutants` baseline runs on `ssrf.rs` emit zero uncompiled Kani mutants) and place `spec_blocked_v4` plus 4 exhaustive bitvector harnesses in `crates/camel-api/src/ssrf_kani.rs` (zero new crate dependencies, zero `#[mutants::skip]`, explicit non-glob imports, zero `.unwrap()`/`.expect()`/`unsafe`, no constructors on sealed types) covering all `2^32` IPv4 and `2^128` IPv6 inputs: `kani_ipv4_mapped_parity`, `kani_nat64_wkp_parity`, `kani_ipv4_blocked_spec_equivalence`, and `kani_ipv6_blocked_ranges_and_parity`.
- Add an isolated `devShells.kani` in `flake.nix` pinning Kani `0.68.0` (`kaniVersion`) and Rust `nightly-2026-08-21` (`kaniRustDate`, `components = ["llvm-tools", "rustc-dev", "rust-src", "rustfmt"]`) using raw-hex archive SHA-256 digests (`x86_64-linux` and `aarch64-linux`), matching the verified `kani-0.68.0` release tarball layout, leaving `devShells.default`, `devShells.verus`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, `sccache`, and `flake.lock` untouched.
- Add a parallel, non-blocking `kani-proof` job to `.github/workflows/assurance-monthly.yml` (mirroring `verus-proof`), wire it into the `report` job and `scripts/assurance-report-body.sh`, and update `scripts/tests/assurance-report-body-test.sh` and `scripts/tests/assurance-workflow-shape-test.sh`.

Excluded:
- Changing `is_ssrf_blocked_ip` or `SsrfPolicy` public API or IP blocking behavior.
- Adding Kani dependencies to `crates/camel-api/Cargo.toml` or any workspace crate.
- Adding `cfg(loom)` or Loom harnesses (tracked separately under `rc-cp3ds.2`).
- Adding Kani to `AGENTS.md ## QUALITY GATES` or `AGENTS.md ## COMPONENT LANES`.
- Updating `flake.lock` or modifying `devShells.default` or `devShells.verus`.

## Acceptance criteria

- `crates/camel-api/src/ssrf.rs` routes `IpAddr::V4`, `::ffff:0:0/96` IPv4-mapped IPv6, and `64:ff9b::/96` NAT64 WKP through one private `is_ssrf_blocked_v4` helper with zero behavior change and all existing `camel-api` tests passing.
- `nix develop .#kani -c cargo kani -p camel-api` verifies all 4 bitvector harnesses (`kani_ipv4_mapped_parity`, `kani_nat64_wkp_parity`, `kani_ipv4_blocked_spec_equivalence`, `kani_ipv6_blocked_ranges_and_parity`) with zero failures and recorded per-harness CBMC timing (`<1s` target per harness).
- Workspace `scripts/gates-local.sh` passes cleanly (including `cargo clippy --workspace --all-features ... -- -D warnings`, `lint-unwrap`, `lint-glob-imports`, `lint-unsafe-safety`, and `camel-api`'s local lane) with zero diff on `flake.lock` and untouched `devShells.default` / `devShells.verus`.
- `.github/workflows/assurance-monthly.yml` executes `kani-proof` non-blockingly with lockstep, SHA-256 checksum, unpacked `rust-toolchain-version` / `rustc-version` / `cargo kani --version`, linked worktree, and cold-checkout checks, feeding `art-kani-proof` into `scripts/assurance-report-body.sh`.
- Offline assurance test suites (`bash scripts/tests/assurance-report-body-test.sh` and `bash scripts/tests/assurance-workflow-shape-test.sh`) pass cleanly with Kani coverage.

## Risk budget

Acceptable: refactoring a duplicated private predicate inside `crates/camel-api/src/ssrf.rs`, adding a workspace `check-cfg` entry for `cfg(kani)`, adding `#[cfg(kani)]` proof harnesses, adding an isolated `devShells.kani` in `flake.nix`, and adding non-blocking monthly CI/report plumbing.

Out of bounds: altering SSRF blocking semantics, adding new crate dependencies to `camel-api`, modifying `devShells.default`, `devShells.verus`, or `flake.lock`, weakening `xtask` lints or `assurance-monthly` anti-obstruction rules, adding Kani to `AGENTS.md ## QUALITY GATES`, or building in the main checkout.
