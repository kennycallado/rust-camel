# Design: kani-ssrf-ip-parity

## Approach

Deliver ADR-0107's Kani bounded model-checking tier for `crates/camel-api/src/ssrf.rs` (`rc-cp3ds.6`, Stage 0b-b of `rc-cp3ds.2`). `camel-api` is the pure contract crate holding canonical SSRF IP classification on the outbound data/security boundary (ADR-0001, ADR-0032, ADR-0033); verifying this synchronous bit-level predicate directly under `#[cfg(kani)]` preserves the data/control plane boundary, ADR-0055 publishability, ADR-0061 sealing discipline, and ADR-0064/ADR-0069 test-tier orthogonality.

### 1. Single-source IPv4 SSRF classification (`crates/camel-api/src/ssrf.rs`)

Extract a private helper inside `crates/camel-api/src/ssrf.rs`:

```rust
fn is_ssrf_blocked_v4(v4: &std::net::Ipv4Addr) -> bool
```

containing the exact 10-clause IPv4 block predicate currently in `IpAddr::V4(v4)`:
- `v4.is_private()` (RFC 1918: `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`)
- `v4.is_loopback()` (`127.0.0.0/8`)
- `v4.is_link_local()` (`169.254.0.0/16`)
- `v4.is_broadcast()` (`255.255.255.255`)
- `v4.is_multicast()` (`224.0.0.0/4`)
- `v4.is_unspecified()` (`0.0.0.0`)
- `v4.octets()[0] == 0` (`0.0.0.0/8`)
- CGN `100.64.0.0/10` (RFC 6598): `v4.octets()[0] == 100 && (v4.octets()[1] >= 64 && v4.octets()[1] <= 127)`
- Benchmark `198.18.0.0/15` (RFC 2544): `v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19)`
- Reserved future-use `240.0.0.0/4` (RFC 1112): `v4.octets()[0] >= 240`

Route all three IPv4 classification paths through `is_ssrf_blocked_v4`:
1. `IpAddr::V4(v4) => is_ssrf_blocked_v4(v4)`
2. IPv4-mapped IPv6 (`::ffff:0:0/96`): `v6.to_ipv4_mapped().is_some_and(|v4| is_ssrf_blocked_v4(&v4))`
3. NAT64 Well-Known Prefix (`64:ff9b::/96`, RFC 6052): `nat64_embedded_blocked(v6)` extracts `v4` from `s[6]` and `s[7]` and calls `is_ssrf_blocked_v4(&v4)` directly instead of wrapping in `IpAddr::V4` and recursing into `is_ssrf_blocked_ip`.

This produces zero behavioral change, zero public API change, zero production `.unwrap()`/`.expect()`, and zero `unsafe`, while also removing duplicated mutant sites in `ssrf.rs` (which is a `.cargo/mutants.toml` baseline file).

### 2. Workspace `cfg(kani)` lint config & exhaustive Kani harnesses

#### Workspace `check-cfg` (`Cargo.toml`)
`crates/camel-api/Cargo.toml` inherits `[lints] workspace = true`, so Cargo forbids a per-crate `[lints.rust]` table (ADR-0107 §2). Add to root `Cargo.toml` under `[workspace.lints.rust]`:

```toml
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }
```

This keeps `cargo clippy --workspace --all-features --all-targets -- -D warnings` clean without weakening `unexpected_cfgs` for unknown flags.

#### Bitvector harnesses (`crates/camel-api/src/ssrf.rs` + `crates/camel-api/src/ssrf_kani.rs`)
Wire `kani_proofs` out-of-line using `camel-api`'s existing `#[path]` idiom (`metrics.rs:590`, `user_metrics.rs:1188`):
- In `crates/camel-api/src/ssrf.rs`: `#[cfg(kani)] #[path = "ssrf_kani.rs"] mod kani_proofs;`
- In `crates/camel-api/src/ssrf_kani.rs`: `spec_blocked_v4` and the 4 `#[kani::proof]` harnesses.

**Why out-of-line:** `cargo-mutants 27.1.0` does not skip inline `#[cfg(kani)]` blocks, `crates/camel-api/src/ssrf.rs` is a `.cargo/mutants.toml` baseline file invoked with `cargo mutants --no-config --file crates/camel-api/src/ssrf.rs` (ignoring `.cargo/mutants.toml` `exclude_re`), and `#[mutants::skip]` would violate zero new crate dependencies. Moving the harness body into `crates/camel-api/src/ssrf_kani.rs` yields zero mutants from `ssrf.rs` under `cargo-mutants` while keeping zero new dependencies. Because workspace `xtask` scanners (`lint-unwrap`, `lint-glob-imports`, `lint-unsafe-safety`) only exclude `#[cfg(test)]` blocks, `ssrf_kani.rs` MUST still satisfy all production lint rules: explicit non-glob imports (`use super::is_ssrf_blocked_ip;`, `use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};`), zero `.unwrap()`/`.expect()`, zero `unsafe`, zero `#[mutants::skip]`, and zero constructors on sealed types (ADR-0061 Rule 8, ADR-0107 §2).

Define 4 `#[kani::proof]` harnesses over symbolic bitvectors (zero loops, pure bit-level arithmetic, `<1s` CBMC target per harness):

1. **`kani_ipv4_mapped_parity`** (`2^32` inputs):
   - `let bits: u32 = kani::any();`
   - `let v4 = Ipv4Addr::from(bits);`
   - `let mapped = v4.to_ipv6_mapped();`
   - Assert `is_ssrf_blocked_ip(&IpAddr::V6(mapped)) == is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
2. **`kani_nat64_wkp_parity`** (`2^32` inputs):
   - `let bits: u32 = kani::any();`
   - `let v4 = Ipv4Addr::from(bits);`
   - `let nat64 = Ipv6Addr::new(0x0064, 0xff9b, 0, 0, 0, 0, (bits >> 16) as u16, bits as u16);`
   - Assert `is_ssrf_blocked_ip(&IpAddr::V6(nat64)) == is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
3. **`kani_ipv4_blocked_spec_equivalence`** (`2^32` inputs):
   - `let bits: u32 = kani::any();`
   - Independent RFC CIDR bit-mask oracle `spec_blocked_v4(bits: u32) -> bool` using pure bitmasks (without calling `Ipv4Addr::is_*`):
     - `0.0.0.0/8`: `(bits & 0xff00_0000) == 0x0000_0000` (covers `0.0.0.0`)
     - `10.0.0.0/8`: `(bits & 0xff00_0000) == 0x0a00_0000`
     - `100.64.0.0/10`: `(bits & 0xffc0_0000) == 0x6440_0000`
     - `127.0.0.0/8`: `(bits & 0xff00_0000) == 0x7f00_0000`
     - `169.254.0.0/16`: `(bits & 0xffff_0000) == 0xa9fe_0000`
     - `172.16.0.0/12`: `(bits & 0xfff0_0000) == 0xac10_0000`
     - `192.168.0.0/16`: `(bits & 0xffff_0000) == 0xc0a8_0000`
     - `198.18.0.0/15`: `(bits & 0xfffe_0000) == 0xc612_0000`
     - `224.0.0.0/4`: `(bits & 0xf000_0000) == 0xe000_0000`
     - `240.0.0.0/4`: `(bits & 0xf000_0000) == 0xf000_0000` (covers `255.255.255.255`)
   - Assert `is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits))) == spec_blocked_v4(bits)` (proving both exact RFC equivalence and panic-freedom over all `2^32` inputs).
4. **`kani_ipv6_blocked_ranges_and_parity`** (`2^128` inputs):
   - `let bits: u128 = kani::any();`
   - `let v6 = Ipv6Addr::from(bits);`
   - `let blocked = is_ssrf_blocked_ip(&IpAddr::V6(v6));` (proving panic-freedom over all `2^128` inputs).
   - Independent IPv6 bit-range oracle verifying exact equivalence across all `2^128` addresses:
     - Unspecified `::/128`: `bits == 0`
     - Loopback `::1/128`: `bits == 1`
     - Multicast `ff00::/8`: `(bits >> 120) == 0xff`
     - ULA `fc00::/7`: `(bits >> 121) == 0x7e`
     - Link-local `fe80::/10`: `(bits >> 118) == 0x3fa`
     - Deprecated site-local `fec0::/10` (RFC 3879): `(bits >> 118) == 0x3fb`
     - 6to4 `2002::/16` (RFC 3056): `(bits >> 112) == 0x2002`
     - Teredo `2001::/32` (RFC 4380): `(bits >> 96) == 0x2001_0000`
     - IPv4-mapped `::ffff:0:0/96`: `(bits >> 32) == 0xffff` -> parity with `is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits as u32)))` (and `spec_blocked_v4(bits as u32)`)
     - NAT64 WKP `64:ff9b::/96` (RFC 6052): `(bits >> 32) == (0x0064_ff9bu128 << 64)` -> parity with `is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits as u32)))` (and `spec_blocked_v4(bits as u32)`)
   - Assert exact bidirectional equality (`blocked == expected`), proving zero false negatives and zero unintended range widening across all `2^128` IPv6 inputs.

### 3. Isolated `devShells.kani` in `flake.nix` (ADR-0107 §4)

#### Verified `kani-0.68.0` release tarball layout
Inspection of `kani-0.68.0-x86_64-unknown-linux-gnu.tar.gz` (`sha256:32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3`) and Kani `0.68.0` `kani-driver` source (`main.rs`, `session.rs`, `call_cargo.rs`, `version.rs`, `kani-dependencies`) confirms:
- Top-level directory: `kani-0.68.0/` (145 entries; no `pyroot/`).
- `bin/`: `kani-driver`, `kani-compiler`, `kani-cov`, `cbmc` (6.11.0), `goto-cc`, `goto-analyzer`, `goto-instrument`, `kissat` (4.0.1). Neither `cargo-kani` nor `kani` exists as a separate binary in the archive.
- `lib/`: `libkani.rlib`, `libkani_core-*.rlib`, `libkani_macros.so`, `libstd.rlib`, `rustlib/<triple>/lib/*`.
- `library/`: `kani/` (including `library/kani/kani_lib.c`), `kani_macros/`, `std/`.
- `no_core/lib/`, `playback/lib/`, `scripts/` (empty).
- Metadata: `rust-toolchain-version` (`nightly-2026-08-21-x86_64-unknown-linux-gnu`), `rustc-version` (`rustc 1.100.0-nightly (8925ea358 2026-08-20)`), `license-notes.txt`.
- Runtime path resolution in `kani-driver`:
  - `InstallType::new()` resolves `std::env::current_exe().parent()`. When that ends with `bin`, `base_folder()` is its parent (`$KANI_ROOT`), from which `kani-driver` locates `bin/kani-compiler`, `lib/`, `playback/lib/`, `no_core/lib/`, `library/kani/kani_lib.c`, and **`$KANI_ROOT/toolchain/bin/cargo`**.
  - `kani-compiler` links against `librustc_driver-*.so` with `RUNPATH` containing `$ORIGIN/../toolchain/lib`.
  - `kani-driver` detects `cargo-kani` vs standalone `kani` via `argv[1] == "kani"` (when invoked by `cargo kani`) or `argv[0]` basename (`cargo-kani` vs `kani`).
  - `kani-driver` invokes `cbmc`, `goto-cc`, `goto-instrument`, and `kissat` from `PATH` and checks `cbmc --version` against its compiled-in `kani-dependencies` pin (`CBMC_VERSION="6.11.0"`, `KISSAT_VERSION="4.0.1"`).

#### Packaging & solver decision
- Pin `kaniVersion = "0.68.0"`, `kaniRustDate = "2026-08-21"`, and raw 64-hex `kaniSources` (`x86_64-linux` and `aarch64-linux`) using the exact release URL template `https://github.com/model-checking/kani/releases/download/kani-${kaniVersion}/kani-${kaniVersion}-{x86_64,aarch64}-unknown-linux-gnu.tar.gz`, single-sourced with CI `KANI_X86_LINUX_SHA256`.
- Define `kaniToolchain = pkgs.rust-bin.nightly.${kaniRustDate}.default.override { extensions = [ "llvm-tools" "rustc-dev" "rust-src" "rustfmt" ]; };` (already present in locked `flake.lock`).
- Build `kaniBin` (when `kaniSources ? ${system}`) with `pkgs.stdenv.mkDerivation`:
  - `src = pkgs.fetchurl { inherit (kaniSources.${system}) url sha256; };`
  - `dontConfigure = true; dontBuild = true; dontStrip = true;`
  - `nativeBuildInputs = [ pkgs.autoPatchelfHook pkgs.makeWrapper ];`
  - `buildInputs = [ kaniToolchain pkgs.stdenv.cc.cc.lib pkgs.zlib ];`
  - `appendRunpaths = [ "${kaniToolchain}/lib" ];`
  - `installPhase`: copy unpacked tree into `$out/libexec/kani/`, ensure `+x` on `$out/libexec/kani/bin/*`, create `ln -s "${kaniToolchain}" "$out/libexec/kani/toolchain"` (satisfying both `kani-driver`'s `toolchain/bin/cargo` lookup and `kani-compiler`'s `$ORIGIN/../toolchain/lib` `RUNPATH`), and create wrappers:
    - `makeWrapper "$out/libexec/kani/bin/kani-driver" "$out/bin/cargo-kani" --argv0 cargo-kani --prefix PATH : "$out/libexec/kani/bin"`
    - `makeWrapper "$out/libexec/kani/bin/kani-driver" "$out/bin/kani" --argv0 kani --prefix PATH : "$out/libexec/kani/bin"`
- **Bundled solvers vs `pkgs.cbmc`/`pkgs.kissat`:** Locked `nixpkgs` ships `pkgs.cbmc` `6.9.0` and `pkgs.kissat` `4.0.4`, whereas `kani-0.68.0` bundles `cbmc` `6.11.0` and `kissat` `4.0.1` and warns when `cbmc` on `PATH` differs from `6.11.0`. Using the `autoPatchelfHook`-patched bundled `cbmc`/`goto-*`/`kissat` from `$out/libexec/kani/bin` (prepended via `makeWrapper`) eliminates the version mismatch warning and keeps local `devShells.kani` 100% solver-identical to CI `ubuntu-latest`.
- Guard `devShells.kani` with `pkgs.lib.optionalAttrs (kaniSources ? ${system})` so `eachDefaultSystem` continues to evaluate cleanly on Darwin.
- `devShells.kani` provides `kaniToolchain`, `kaniBin`, `pkgs.pkg-config`, `pkgs.libclang`, `pkgs.python3`, and `pkgs.jq` inside `pkgs.mkShell` (which includes `stdenv.cc`), exports `LIBCLANG_PATH` and `BINDGEN_EXTRA_CLANG_ARGS`, and in `shellHook` runs:
  - `unset RUSTC_WRAPPER` (preventing nested `devShells.default` `sccache` inheritance)
  - `export CARGO_TARGET_DIR="$HOME/.cache/rust-camel-kani-target"` (isolating Kani build artifacts from `./target`; `kani-driver` appends `/kani` under `CARGO_TARGET_DIR`).
- Leave `devShells.default`, `devShells.verus`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, `sccache`, and `flake.lock` untouched.

### 4. Non-blocking `kani-proof` leg in `.github/workflows/assurance-monthly.yml` & report integration (ADR-0107 §2, §5)

Mirror the `verus-proof` job structure and anti-obstruction contract:
- Workflow `env:` pins:
  - `KANI_VERSION: "0.68.0"`
  - `KANI_RUST_TOOLCHAIN: "nightly-2026-08-21"`
  - `KANI_X86_LINUX_SHA256: "32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3"`
- Parallel `kani-proof` job (`runs-on: ubuntu-latest`, `timeout-minutes: 60`):
  - `dtolnay/rust-toolchain` pinned to `KANI_RUST_TOOLCHAIN` with `components: llvm-tools, rustc-dev, rust-src, rustfmt`.
  - **Infra gates (fail job):**
    1. Lockstep check (`flake.nix` `kaniVersion`, `kaniRustDate`, and `kaniSources.x86_64-linux.sha256` == CI `env:` pins).
    2. Cached (`actions/cache`, key `kani-bin-${KANI_VERSION}-${KANI_X86_LINUX_SHA256}-${runner.os}`, no matrix keys) SHA-256-verified download (`sha256sum -c`) and unpack into `$RUNNER_TEMP/kani-bin` with `cargo-kani` and `kani` symlinks to `kani-driver` in `bin/`.
    3. Symlink `$RUNNER_TEMP/kani-bin/toolchain -> $(rustc --print sysroot)` (refreshed on every run including cache hits), prepend `$RUNNER_TEMP/kani-bin/bin` to `$GITHUB_PATH`, verify unpacked `rust-toolchain-version` matches `${KANI_RUST_TOOLCHAIN}-x86_64-unknown-linux-gnu`, verify `$(rustc --version)` matches unpacked `$RUNNER_TEMP/kani-bin/rustc-version` exactly (failing closed on compiler ABI drift before invoking `kani-compiler`), and verify `cargo kani --version` reports `KANI_VERSION` (without `grep -q` under `pipefail`).
    4. If `Swatinem/rust-cache` is used in `kani-proof`, it MUST set `cache-targets: false` so `./target` is never materialized in the main checkout.
    5. `Cold-checkout assertion` (`if: always()`, failing if `./target` exists in the main checkout).
    6. `actions/upload-artifact` (`if: always()`, `name: art-kani-proof`, `retention-days: 90`, `if-no-files-found: error`) uploading `kani-summary.txt` and `kani-verify.log`.
  - **Verification step (anti-obstruction, exits 0 on proof findings):**
    - Create linked worktree `$RUNNER_TEMP/kani-wt` and evidence dir `$RUNNER_TEMP/kani-evidence`.
    - Run `CARGO_TARGET_DIR="$RUNNER_TEMP/kani-target" cargo kani -p camel-api` with `set -e`-safe exit capture (`|| kani_ec=$?`) and `|| true` guards on every log `grep`, writing `status=PASS|FAIL`, `kani_version`, `rust_toolchain`, `kani_exit`, `kani_secs`, verification summary lines, and failure excerpts into `$RUNNER_TEMP/kani-evidence/kani-summary.txt`, then `exit 0`.
- `report` job & report script:
  - Add `kani-proof` to `report.needs` and pass `KANI_RESULT: ${{ needs.kani-proof.result }}`.
  - Update `scripts/assurance-report-body.sh`:
    - Default `KANI_RESULT="${KANI_RESULT:-unknown}"`.
    - Lookup `KANIF="$(find_artifact art-kani-proof kani-summary.txt)"`.
    - Emit `| kani-proof | %s |` directly after `| verus-proof | %s |` (preserving `mutants-baseline-retry` after `mutants-baseline` and `verus-proof` after `mutants-rotating`).
    - Emit `## Kani bounded model checking` section (after `## Verus formal verification`), rendering `MISSING KANI SUMMARY (infra failure)` when absent.
    - Append `kani` to `INFRA_MISSING` when `$KANIF` is absent; emit `KANIF=%s` in `OUT_ENV`.
  - Update `scripts/tests/assurance-report-body-test.sh` (`make_kani_artifact` + `make_kani_failed_proof_artifact`, `make_all_present`, all 10 non-`make_all_present` test fixtures — `t_baseline_missing`, `t_fuzz_missing`, `t_rotation_missing`, `t_baseline_legs_all_present`, `t_baseline_legs_one_missing`, `t_baseline_legs_partial`, `t_retry_no_config_falls_back_to_legacy`, `t_verus_missing`, `t_verus_proof_failure_non_infra`, `t_publish_zero_survivors_prev_exists` — plus `run_body_to`, `prepare_publish_env`, `run_publish`, `unset SCEN_KANI_RESULT KANIF` in `main()`, exact `INFRA_MISSING` strings such as `"baseline rotating fuzz verus kani"`, and new `t_kani_missing`, `t_kani_proof_failure_non_infra`, and `t_kani_table_row_placement` tests) and `scripts/tests/assurance-workflow-shape-test.sh` (`check_kani_proof_job` including `rust-toolchain-version` and `rustc-version` checks, plus `check_report_needs_kani`).
- Kani MUST NOT enter `AGENTS.md ## QUALITY GATES` or `AGENTS.md ## COMPONENT LANES` (ADR-0107 §5).

## Affected crates

- Workspace crates: `camel-api` (`crates/camel-api/src/ssrf.rs`, `crates/camel-api/src/ssrf_kani.rs`), root `Cargo.toml` (`[workspace.lints.rust]`).
- Tooling & CI: `flake.nix`, `.github/workflows/assurance-monthly.yml`, `scripts/assurance-report-body.sh`, `scripts/tests/assurance-report-body-test.sh`, `scripts/tests/assurance-workflow-shape-test.sh`.
