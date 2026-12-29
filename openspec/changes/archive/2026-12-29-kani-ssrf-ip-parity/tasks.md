# Tasks: kani-ssrf-ip-parity

## Nix Toolchain Isolation

### Task 1.1: Add isolated `devShells.kani` in `flake.nix`

**Covers spec requirements:**
- `Isolated devShells.kani in flake.nix` (Scenarios: Kani shell exposes pinned toolchain and driver without sccache coupling; Default and Verus devShells and flake.lock remain undisturbed)

**Files:**
- `flake.nix` (modified)

**Steps:**
1. Record the pre-edit derivation paths of `devShells.default` and `devShells.verus` in the feature worktree by running `nix eval .#devShells.x86_64-linux.default.drvPath` and `nix eval .#devShells.x86_64-linux.verus.drvPath` so Step 4 can verify byte-for-byte identity of both existing shells. Do not edit `flake.lock`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, `verusVersion`, `verusToolchain`, `verusBin`, `commonArgs`, `devShells.default`, or `devShells.verus`.
2. In `flake.nix`, inside the `let` block of `flake-utils.lib.eachDefaultSystem` (immediately after `verusBin`), add isolated Kani bindings:
   - Pin `kaniVersion = "0.68.0";` and `kaniRustDate = "2026-08-21";`.
   - Define `kaniSources` keyed by Linux systems using raw 64-hex `sha256` archive digests:
     - `x86_64-linux = { url = "https://github.com/model-checking/kani/releases/download/kani-${kaniVersion}/kani-${kaniVersion}-x86_64-unknown-linux-gnu.tar.gz"; sha256 = "32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3"; };`
     - `aarch64-linux = { url = "https://github.com/model-checking/kani/releases/download/kani-${kaniVersion}/kani-${kaniVersion}-aarch64-unknown-linux-gnu.tar.gz"; sha256 = "0042d2688bf1550270def4a79c96aaeea138631818cb4ab5480120f2d51a942c"; };`
   - Define `kaniToolchain = pkgs.rust-bin.nightly.${kaniRustDate}.default.override { extensions = [ "llvm-tools" "rustc-dev" "rust-src" "rustfmt" ]; };`.
   - Define `kaniBin` (bound when `kaniSources ? ${system}`) as a `pkgs.stdenv.mkDerivation` with:
     - `pname = "kani";`
     - `version = kaniVersion;`
     - `src = pkgs.fetchurl { inherit (kaniSources.${system}) url sha256; };`
     - `dontConfigure = true; dontBuild = true; dontStrip = true;` (so `fixupPhase` preserves prebuilt `.so`/`.rlib` metadata while `autoPatchelfHook` patches ELF headers).
     - `nativeBuildInputs = [ pkgs.autoPatchelfHook pkgs.makeWrapper ];`
     - `buildInputs = [ kaniToolchain pkgs.stdenv.cc.cc.lib pkgs.zlib ];`
     - `appendRunpaths = [ "${kaniToolchain}/lib" ];`
     - `installPhase`: create `"$out/libexec/kani"` and `"$out/bin"`, copy the entire unpacked `kani-0.68.0` tree (`bin/`, `lib/`, `library/`, `no_core/`, `playback/`, `scripts/`, `rust-toolchain-version`, `rustc-version`, `license-notes.txt`) via `cp -a . "$out/libexec/kani/"`, ensure `+x` on every file under `"$out/libexec/kani/bin"`, create the required toolchain symlink `ln -s "${kaniToolchain}" "$out/libexec/kani/toolchain"` (used by `kani-driver`'s `InstallType::Release` to locate `toolchain/bin/cargo` and by `kani-compiler`'s `$ORIGIN/../toolchain/lib` `RUNPATH`), and wrap `$out/libexec/kani/bin/kani-driver` into `$out/bin/cargo-kani` and `$out/bin/kani`:
       - `makeWrapper "$out/libexec/kani/bin/kani-driver" "$out/bin/cargo-kani" --argv0 cargo-kani --prefix PATH : "$out/libexec/kani/bin"`
       - `makeWrapper "$out/libexec/kani/bin/kani-driver" "$out/bin/kani" --argv0 kani --prefix PATH : "$out/libexec/kani/bin"`
       Do NOT add `pkgs.cbmc` (`6.9.0`) or `pkgs.kissat` (`4.0.4`) to `devShells.kani`; prepending `$out/libexec/kani/bin` uses the tarball's bundled `cbmc` (`6.11.0`), `goto-cc`, `goto-analyzer`, `goto-instrument`, and `kissat` (`4.0.1`) with zero CBMC version-mismatch warning.
3. In `flake.nix`, merge `devShells.kani` after the `verusSources` `optionalAttrs` block using `// pkgs.lib.optionalAttrs (kaniSources ? ${system}) { kani = pkgs.mkShell { /* options below */ }; }` where `devShells.kani` sets:
   - `packages = [ kaniToolchain kaniBin pkgs.pkg-config pkgs.libclang pkgs.python3 pkgs.jq ];`
   - `LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";`
   - `BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include";`
   - `shellHook` running `unset RUSTC_WRAPPER` and `export CARGO_TARGET_DIR="$HOME/.cache/rust-camel-kani-target"`.
4. Run all Task 1.1 verification tests from the feature worktree root. Remember that `rustc --version` for `nightly-2026-08-21` prints `rustc 1.100.0-nightly (8925ea358 2026-08-20)` (commit date is one day earlier than the channel date), so verify `rustc --version` against `$(cat "$kani_libexec/rustc-version")` rather than grepping `nightly-2026-08-21` from `rustc --version`.

**Tests:**
- `kani_shell_pinned_versions_and_env` (Nix devShell check):
  - **setup:** Feature worktree with updated `flake.nix`.
  - **action:** Run `nix develop .#kani -c bash -c 'set -euo pipefail; kani_bin=$(command -v cargo-kani); kani_root=$(dirname "$(dirname "$kani_bin")")/libexec/kani; test "$(rustc --version)" = "$(cat "$kani_root/rustc-version")"; grep -Fxq "nightly-2026-08-21-x86_64-unknown-linux-gnu" "$kani_root/rust-toolchain-version"; cargo kani --version | grep -F "0.68.0"; kani --version | grep -F "0.68.0"; "$kani_root/bin/cbmc" --version | grep -F "6.11.0"; test -z "${RUSTC_WRAPPER:-}"; test "$CARGO_TARGET_DIR" = "$HOME/.cache/rust-camel-kani-target"'`.
  - **assert:** `rustc --version` matches unpacked `rustc-version` (`rustc 1.100.0-nightly (8925ea358 2026-08-20)`); unpacked `rust-toolchain-version` equals `nightly-2026-08-21-x86_64-unknown-linux-gnu`; `cargo kani --version` and `kani --version` report `0.68.0`; bundled `libexec/kani/bin/cbmc --version` reports `6.11.0`; `RUSTC_WRAPPER` is unset; `CARGO_TARGET_DIR` equals `$HOME/.cache/rust-camel-kani-target`.
  - **command:** `nix develop .#kani -c bash -c 'set -euo pipefail; kani_bin=$(command -v cargo-kani); kani_root=$(dirname "$(dirname "$kani_bin")")/libexec/kani; test "$(rustc --version)" = "$(cat "$kani_root/rustc-version")"; grep -Fxq "nightly-2026-08-21-x86_64-unknown-linux-gnu" "$kani_root/rust-toolchain-version"; cargo kani --version | grep -F "0.68.0"; kani --version | grep -F "0.68.0"; "$kani_root/bin/cbmc" --version | grep -F "6.11.0"; test -z "${RUSTC_WRAPPER:-}"; test "$CARGO_TARGET_DIR" = "$HOME/.cache/rust-camel-kani-target"'`
  - **expected:** Fails (`flake does not provide attribute devShells.*.kani`) before Step 3; exits 0 after Step 3.
- `kani_shell_clears_nested_rustc_wrapper` (Nix devShell isolation check):
  - **setup:** Parent environment with `RUSTC_WRAPPER=sccache`.
  - **action:** Run `RUSTC_WRAPPER=sccache nix develop .#kani -c bash -c 'test -z "${RUSTC_WRAPPER:-}"'`.
  - **assert:** Exits 0, confirming `shellHook` clears inherited `RUSTC_WRAPPER`.
  - **command:** `RUSTC_WRAPPER=sccache nix develop .#kani -c bash -c 'test -z "${RUSTC_WRAPPER:-}"'`
  - **expected:** Fails before Step 3; exits 0 after Step 3.
- `existing_shells_darwin_eval_and_lock_unchanged` (Flake isolation check):
  - **setup:** Recorded pre-edit `devShells.x86_64-linux.default.drvPath` and `devShells.x86_64-linux.verus.drvPath` from Step 1.
  - **action:** Evaluate post-edit `devShells.x86_64-linux.default.drvPath`, `devShells.x86_64-linux.verus.drvPath`, `devShells.aarch64-darwin` attr names, and `git diff flake.lock`.
  - **assert:** Both `default` and `verus` `drvPath`s equal the Step 1 values byte-for-byte; `aarch64-darwin` evaluates to `["default"]`; `git diff flake.lock` is empty.
  - **command:** `nix eval .#devShells.x86_64-linux.default.drvPath && nix eval .#devShells.x86_64-linux.verus.drvPath && nix eval --json .#devShells.aarch64-darwin --apply builtins.attrNames && test -z "$(git diff flake.lock)"`
  - **expected:** Matches Step 1 `drvPath`s identically, Darwin prints `["default"]`, and `flake.lock` diff is empty.

**Acceptance:**
- `nix develop .#kani -c cargo kani --version` exits 0 and prints `0.68.0`.
- Bundled `libexec/kani/bin/cbmc --version` inside `nix develop .#kani` exits 0 and prints `6.11.0`.
- `rustc --version` inside `nix develop .#kani` equals the unpacked `libexec/kani/rustc-version` (`rustc 1.100.0-nightly (8925ea358 2026-08-20)`).
- `RUSTC_WRAPPER=sccache nix develop .#kani -c bash -c 'test -z "${RUSTC_WRAPPER:-}"'` exits 0 and `CARGO_TARGET_DIR` resolves to `$HOME/.cache/rust-camel-kani-target`.
- `nix eval .#devShells.x86_64-linux.default.drvPath` and `nix eval .#devShells.x86_64-linux.verus.drvPath` match pre-edit values byte-for-byte, `nix eval --json .#devShells.aarch64-darwin --apply builtins.attrNames` outputs `["default"]`, and `git diff flake.lock` is empty.

- [x] 1.1

## SSRF Single-Source Dedup and Kani Bitvector Harnesses

### Task 1.2: Configure workspace `cfg(kani)`, extract `is_ssrf_blocked_v4`, and add out-of-line Kani SSRF bitvector harnesses

**Covers spec requirements:**
- `Single-source IPv4 SSRF classification in camel-api` (Scenario: IPv4, IPv4-mapped IPv6, and NAT64 WKP share one IPv4 predicate without behavior change)
- `Workspace cfg(kani) lint config and exhaustive Kani SSRF bitvector harnesses` (Scenarios: Kani exhaustively verifies all four SSRF bitvector harnesses; Standard workspace clippy, xtask lints, and cargo-mutants stay clean with cfg(kani) harnesses)

**Files:**
- `Cargo.toml` (modified)
- `crates/camel-api/src/ssrf.rs` (modified)
- `crates/camel-api/src/ssrf_kani.rs` (new)

**Steps:**
1. In root `Cargo.toml`, under `[workspace.lints.rust]` (immediately after `dead_code = "warn"`), add `unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }`. Do not modify `crates/camel-api/Cargo.toml` (which retains `[lints] workspace = true` and gains zero dependencies).
2. In `crates/camel-api/src/ssrf.rs`:
   - Extract a private `fn is_ssrf_blocked_v4(v4: &std::net::Ipv4Addr) -> bool` containing the exact 10-clause IPv4 block predicate currently in `IpAddr::V4(v4)` (`is_private`, `is_loopback`, `is_link_local`, `is_broadcast`, `is_multicast`, `is_unspecified`, `octets()[0] == 0`, CGN `100.64.0.0/10`, benchmark `198.18.0.0/15`, reserved `240.0.0.0/4`), preserving all existing inline RFC comments.
   - Update `is_ssrf_blocked_ip`:
     - Replace the `IpAddr::V4(v4)` body with `is_ssrf_blocked_v4(v4)`.
     - Replace the duplicated inline `v6.to_ipv4_mapped().map(|v4| /* duplicated 10-clause predicate */).unwrap_or(false)` block with `v6.to_ipv4_mapped().is_some_and(|v4| is_ssrf_blocked_v4(&v4))`.
   - Update `nat64_embedded_blocked(v6)` to call `is_ssrf_blocked_v4(&v4)` directly instead of `is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
   - Keep `SsrfPolicy` and `pub fn is_ssrf_blocked_ip(ip: &IpAddr) -> bool` signatures and behavior unchanged; add zero `.unwrap()`/`.expect()` calls and zero `unsafe` blocks.
   - Declare the out-of-line Kani module (above `#[cfg(test)] mod tests`) matching `camel-api`'s existing `#[path]` idiom (`metrics.rs:590`, `user_metrics.rs:1188`):
     ```rust
     #[cfg(kani)]
     #[path = "ssrf_kani.rs"]
     mod kani_proofs;
     ```
3. Create `crates/camel-api/src/ssrf_kani.rs` with explicit non-glob imports (`use super::is_ssrf_blocked_ip;`, `use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};`), zero `.unwrap()`/`.expect()`, zero `unsafe`, zero `#[mutants::skip]`, zero new crate dependencies, and zero constructors on sealed types:
   - Implement independent pure-bitmask helper `fn spec_blocked_v4(bits: u32) -> bool` covering all 10 CIDR ranges without calling `Ipv4Addr::is_*`:
     - `0.0.0.0/8`: `(bits & 0xff00_0000) == 0x0000_0000`
     - `10.0.0.0/8`: `(bits & 0xff00_0000) == 0x0a00_0000`
     - `100.64.0.0/10`: `(bits & 0xffc0_0000) == 0x6440_0000`
     - `127.0.0.0/8`: `(bits & 0xff00_0000) == 0x7f00_0000`
     - `169.254.0.0/16`: `(bits & 0xffff_0000) == 0xa9fe_0000`
     - `172.16.0.0/12`: `(bits & 0xfff0_0000) == 0xac10_0000`
     - `192.168.0.0/16`: `(bits & 0xffff_0000) == 0xc0a8_0000`
     - `198.18.0.0/15`: `(bits & 0xfffe_0000) == 0xc612_0000`
     - `224.0.0.0/4`: `(bits & 0xf000_0000) == 0xe000_0000`
     - `240.0.0.0/4`: `(bits & 0xf000_0000) == 0xf000_0000`
   - Implement the 4 exhaustive `#[kani::proof]` harnesses:
     1. `fn kani_ipv4_mapped_parity()`: symbolic `let bits: u32 = kani::any();`, `let v4 = Ipv4Addr::from(bits);`, `let mapped = v4.to_ipv6_mapped();`, assert `is_ssrf_blocked_ip(&IpAddr::V6(mapped)) == is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
     2. `fn kani_nat64_wkp_parity()`: symbolic `let bits: u32 = kani::any();`, `let v4 = Ipv4Addr::from(bits);`, `let nat64 = Ipv6Addr::new(0x0064, 0xff9b, 0, 0, 0, 0, (bits >> 16) as u16, bits as u16);`, assert `is_ssrf_blocked_ip(&IpAddr::V6(nat64)) == is_ssrf_blocked_ip(&IpAddr::V4(v4))`.
     3. `fn kani_ipv4_blocked_spec_equivalence()`: symbolic `let bits: u32 = kani::any();`, assert `is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits))) == spec_blocked_v4(bits)`.
     4. `fn kani_ipv6_blocked_ranges_and_parity()`: symbolic `let bits: u128 = kani::any();`, `let v6 = Ipv6Addr::from(bits);`, `let blocked = is_ssrf_blocked_ip(&IpAddr::V6(v6));`, compute `expected` from independent bit-range checks (`bits == 0`, `bits == 1`, `(bits >> 120) == 0xff`, `(bits >> 121) == 0x7e`, `(bits >> 118) == 0x3fa`, `(bits >> 118) == 0x3fb`, `(bits >> 112) == 0x2002`, `(bits >> 96) == 0x2001_0000`, `(bits >> 32) == 0xffff` delegating to `spec_blocked_v4(bits as u32)` and asserting parity with `is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits as u32)))`, `(bits >> 32) == (0x0064_ff9bu128 << 64)` delegating to `spec_blocked_v4(bits as u32)` and asserting parity with `is_ssrf_blocked_ip(&IpAddr::V4(Ipv4Addr::from(bits as u32)))`), and assert `blocked == expected`.
4. Run `nix develop -c cargo fmt --all` and execute all Task 1.2 verification commands (recording per-harness CBMC timing from `cargo kani -p camel-api`).

**Tests:**
- `kani_verify_four_ssrf_harnesses` (Kani bounded model checking in `crates/camel-api/src/ssrf_kani.rs`):
  - **setup:** Completed `devShells.kani`, root `Cargo.toml`, `crates/camel-api/src/ssrf.rs`, and `crates/camel-api/src/ssrf_kani.rs`.
  - **action:** Run `nix develop .#kani -c cargo kani -p camel-api`, capturing stdout/stderr and per-harness `Verification Time:` lines.
  - **assert:** Exits 0; reports `Complete - 4 successfully verified harnesses, 0 failures, 4 total`; all 4 harnesses (`kani_ipv4_mapped_parity`, `kani_nat64_wkp_parity`, `kani_ipv4_blocked_spec_equivalence`, `kani_ipv6_blocked_ranges_and_parity`) succeed with zero CBMC version-mismatch warning, and per-harness CBMC verification time is recorded (`<1s` target per harness).
  - **command:** `nix develop .#kani -c cargo kani -p camel-api`
  - **expected:** Finds 0 harnesses before Step 3; verifies 4/4 harnesses with 0 failures and no CBMC mismatch warning after Step 3.
- `camel_api_unit_tests_and_clippy` (Standard workspace tests and clippy):
  - **setup:** Updated `Cargo.toml`, `crates/camel-api/src/ssrf.rs`, and `crates/camel-api/src/ssrf_kani.rs`.
  - **action:** Run `nix develop -c cargo test -p camel-api` and `nix develop -c cargo clippy -p camel-api --all-features --all-targets -- -D warnings`.
  - **assert:** All existing `camel-api` tests (including every `ssrf::tests::*` test) pass with zero failures; `cargo clippy` exits 0 with zero `unexpected_cfgs` or other warnings.
  - **command:** `nix develop -c bash -c 'cargo test -p camel-api && cargo clippy -p camel-api --all-features --all-targets -- -D warnings'`
  - **expected:** `unexpected_cfgs` fails clippy before Step 1; both commands exit 0 after Step 3.
- `ssrf_mutants_list_has_zero_kani_mutants` (`cargo-mutants` regression check):
  - **setup:** Out-of-line `#[cfg(kani)] #[path = "ssrf_kani.rs"] mod kani_proofs;` in `crates/camel-api/src/ssrf.rs`.
  - **action:** Run `nix develop -c cargo mutants --no-config --file crates/camel-api/src/ssrf.rs --list`.
  - **assert:** `cargo mutants --list` exits 0, lists `is_ssrf_blocked_v4` (non-vacuous positive check), contains zero mentions of `ssrf_kani`, `kani_`, or `spec_blocked_v4`, and lists mutants only for `crates/camel-api/src/ssrf.rs` production functions (`SsrfPolicy::allows_internal`, `is_ssrf_blocked_ip`, `is_ssrf_blocked_v4`, `nat64_embedded_blocked`).
  - **command:** `nix develop -c bash -c 'set -e; out=$(cargo mutants --no-config --file crates/camel-api/src/ssrf.rs --list); printf "%s\n" "$out"; printf "%s\n" "$out" | grep -Fq "is_ssrf_blocked_v4"; ! printf "%s\n" "$out" | grep -Eq "ssrf_kani|kani_|spec_blocked_v4"'`
  - **expected:** Exits 0 with zero Kani-harness mutants listed.
- `xtask_production_lints_on_ssrf_and_kani` (Workspace `xtask` lint checks):
  - **setup:** Updated `crates/camel-api/src/ssrf.rs` and new `crates/camel-api/src/ssrf_kani.rs`.
  - **action:** Run `lint-unwrap`, `lint-glob-imports`, and `lint-unsafe-safety` via `cargo xtask`.
  - **assert:** All three `xtask` lints exit 0 with zero violations across `ssrf.rs` and `ssrf_kani.rs`.
  - **command:** `nix develop -c bash -c 'cargo xtask lint-unwrap && cargo xtask lint-glob-imports && cargo xtask lint-unsafe-safety'`
  - **expected:** Exits 0 after Step 3.

**Acceptance:**
- `nix develop .#kani -c cargo kani -p camel-api` exits 0 verifying all 4 harnesses (`4 successfully verified harnesses, 0 failures, 4 total`) with zero CBMC mismatch warning and recorded per-harness CBMC timing.
- `nix develop -c cargo test -p camel-api` and `nix develop -c cargo clippy -p camel-api --all-features --all-targets -- -D warnings` both exit 0.
- `nix develop -c cargo mutants --no-config --file crates/camel-api/src/ssrf.rs --list` emits zero mutants for `ssrf_kani.rs`, `kani_*`, or `spec_blocked_v4`.
- `nix develop -c cargo xtask lint-unwrap`, `cargo xtask lint-glob-imports`, `cargo xtask lint-unsafe-safety`, and `cargo fmt --check --all` all exit 0.
- `git diff crates/camel-api/Cargo.toml` is empty (zero new crate dependencies).

- [x] 1.2

## Non-Blocking Monthly CI and Assurance Report

### Task 1.3: Wire non-blocking `kani-proof` job into `assurance-monthly.yml`, integrate Kani into `assurance-report-body.sh`, and update offline assurance test suites

**Covers spec requirements:**
- `Non-blocking monthly CI kani-proof leg and assurance report integration` (Scenarios: Kani proof finding produces issue evidence without failing the workflow; Infrastructure drift or missing Kani artifact triggers an infra failure; Offline assurance test suites validate Kani report and workflow shape)

**Files:**
- `.github/workflows/assurance-monthly.yml` (modified)
- `scripts/assurance-report-body.sh` (modified)
- `scripts/tests/assurance-report-body-test.sh` (modified)
- `scripts/tests/assurance-workflow-shape-test.sh` (modified)

**Steps:**
1. In `.github/workflows/assurance-monthly.yml`:
   - Update the top header comment to note five parallel tool jobs (`fuzz-deep`, `mutants-baseline`, `mutants-rotating`, `verus-proof`, `kani-proof`), with `verus-proof` and `kani-proof` each owning a 60min cap.
   - Under workflow-level `env:` (immediately after `VERUS_X86_LINUX_SHA256`), add the three Kani pins:
     - `KANI_VERSION: "0.68.0"`
     - `KANI_RUST_TOOLCHAIN: "nightly-2026-08-21"`
     - `KANI_X86_LINUX_SHA256: "32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3"`
   - Add parallel job `kani-proof` (`runs-on: ubuntu-latest`, `timeout-minutes: 60`) immediately after `verus-proof` and before `report` with these ordered steps:
     1. `actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1`
     2. `dtolnay/rust-toolchain@4cda84d5c5c54efe2404f9d843567869ab1699d4` with `toolchain: ${{ env.KANI_RUST_TOOLCHAIN }}` and `components: llvm-tools, rustc-dev, rust-src, rustfmt`.
     3. `Kani pin lockstep (flake.nix == CI pins)` (infra gate — fails job on mismatch): inline `python3` check extracting `kaniVersion`, `kaniRustDate`, and `kaniSources.x86_64-linux.sha256` from `flake.nix` and asserting exact equality with `KANI_VERSION`, `KANI_RUST_TOOLCHAIN` (`"nightly-" + kaniRustDate`), and `KANI_X86_LINUX_SHA256`.
     4. `id: cache-kani` using `actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0` with `path: ${{ runner.temp }}/kani-bin` and `key: kani-bin-${{ env.KANI_VERSION }}-${{ env.KANI_X86_LINUX_SHA256 }}-${{ runner.os }}` (no `matrix` token in any cache key).
     5. `Download, verify SHA-256, and unpack Kani` (`if: steps.cache-kani.outputs.cache-hit != 'true'`; infra gate — fails job on download or checksum error): under `set -euo pipefail`, download `https://github.com/model-checking/kani/releases/download/kani-${KANI_VERSION}/kani-${KANI_VERSION}-x86_64-unknown-linux-gnu.tar.gz` to `"$RUNNER_TEMP/kani.tar.gz"`, verify `printf '%s  %s\n' "$KANI_X86_LINUX_SHA256" "$RUNNER_TEMP/kani.tar.gz" | sha256sum -c -`, unpack into `"$RUNNER_TEMP/kani-unpack"`, move the single top-level directory contents into `"$RUNNER_TEMP/kani-bin/"`, chmod `+x` on `"$RUNNER_TEMP/kani-bin/bin/"*`, create symlinks `ln -sf kani-driver "$RUNNER_TEMP/kani-bin/bin/cargo-kani"` and `ln -sf kani-driver "$RUNNER_TEMP/kani-bin/bin/kani"`, and remove `"$RUNNER_TEMP/kani-unpack"` and `"$RUNNER_TEMP/kani.tar.gz"`.
     6. `Expose Kani on PATH + verify archive rust-toolchain-version, rustc-version, and cargo kani --version` (infra gate — fails job on mismatch, runs on both cache hit and cache miss): under `set -euo pipefail`, refresh `ln -sfn "$(rustc --print sysroot)" "$RUNNER_TEMP/kani-bin/toolchain"`, prepend `"$RUNNER_TEMP/kani-bin/bin"` to `"$GITHUB_PATH"` and `export PATH="$RUNNER_TEMP/kani-bin/bin:$PATH"`, verify `"$RUNNER_TEMP/kani-bin/rust-toolchain-version"` exists and equals `"${KANI_RUST_TOOLCHAIN}-x86_64-unknown-linux-gnu"`, verify `"$RUNNER_TEMP/kani-bin/rustc-version"` exists and equals `"$(rustc --version)"` (exact compiler ABI match before invoking `kani-compiler`), verify `"$RUNNER_TEMP/kani-bin/bin/cbmc" --version` runs cleanly, and verify `cargo kani --version | grep -F "$KANI_VERSION" >/dev/null` (without `grep -q` under `pipefail`).
     7. `Swatinem/rust-cache@eedcf2fb1c22f010a0eb66b92f378c110977f266 # v2` with `cache-targets: false` (keeps `./target` cold for `Cold-checkout assertion`).
     8. `Linked worktree for Kani runs`: `mkdir -p "$RUNNER_TEMP/kani-evidence"` and `git worktree add "$RUNNER_TEMP/kani-wt" HEAD`.
     9. `Run Kani bounded model checking (anti-obstruction)`: inside `"$RUNNER_TEMP/kani-wt"`, guard every command capture against GitHub Actions' default `bash -e`: run `kani_t0=$(date +%s); kani_ec=0; CARGO_TARGET_DIR="$RUNNER_TEMP/kani-target" cargo kani -p camel-api > "$RUNNER_TEMP/kani-evidence/kani-verify.log" 2>&1 || kani_ec=$?; kani_secs=$(( $(date +%s) - kani_t0 ))`, guard every `grep` with `|| true` when collecting the `Complete -` summary line, per-harness `Verification Time:` lines, and (when `kani_ec != 0`) up to 20 failure/panic/error lines, write `"$RUNNER_TEMP/kani-evidence/kani-summary.txt"` (`status=PASS|FAIL`, `kani_version`, `rust_toolchain`, `kani_exit`, `kani_secs`, `kani_results`, timings, and failure excerpt), print it with `cat`, and finish with `exit 0`.
     10. `Cold-checkout assertion` (`if: always()`): `if [ -d ./target ]; then echo "./target created in checkout"; exit 1; fi`.
     11. `Upload Kani evidence` (`if: always()`): `actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2` with `name: art-kani-proof`, `retention-days: 90`, `if-no-files-found: error`, and paths `"${{ runner.temp }}/kani-evidence/kani-summary.txt"` and `"${{ runner.temp }}/kani-evidence/kani-verify.log"`.
   - In the `report` job:
     - Update `needs:` to `[fuzz-deep, mutants-baseline, mutants-baseline-retry, mutants-rotating, verus-proof, kani-proof]`.
     - Add `KANI_RESULT: ${{ needs.kani-proof.result }}` under `env:`.
2. In `scripts/assurance-report-body.sh`:
   - Document `KANI_RESULT (unknown)` in the header comment and initialize `KANI_RESULT="${KANI_RESULT:-unknown}"` immediately after `VERUS_RESULT`.
   - Lookup Kani evidence via `KANIF="$(find_artifact art-kani-proof kani-summary.txt)"` immediately after `VERUSF`.
   - In the `## Tool jobs` table, emit `printf '| kani-proof | %s |\n' "$KANI_RESULT"` directly after `printf '| verus-proof | %s |\n' "$VERUS_RESULT"` (preserving `mutants-baseline-retry` after `mutants-baseline` and `verus-proof` after `mutants-rotating`).
   - Immediately after the `## Verus formal verification` section and before `## Triage checklist (dedup is mandatory)`, emit:
     ```bash
     printf '## Kani bounded model checking\n'
     printf '\n'
     printf '```\n'
     if is_present "$KANIF"; then
       cat "$KANIF"
     else
       printf 'MISSING KANI SUMMARY (infra failure)\n'
     fi
     printf '```\n'
     printf '\n'
     ```
   - In `INFRA_MISSING` assembly (immediately after the `verus` check), append `kani` when `! is_present "$KANIF"`, and emit `printf 'KANIF=%s\n' "$KANIF"` to `$OUT_ENV` right after `VERUSF`.
3. In `scripts/tests/assurance-report-body-test.sh`:
   - Add `make_kani_artifact` (creates `$root/art-kani-proof/kani-summary.txt` with `status=PASS`, `kani_exit=0`, `kani_results=Complete - 4 successfully verified harnesses, 0 failures, 4 total`) and `make_kani_failed_proof_artifact` (creates `$root/art-kani-proof/kani-summary.txt` with `status=FAIL`, `kani_exit=1`, `kani_results=Complete - 3 successfully verified harnesses, 1 failures, 4 total`, and a failure excerpt line).
   - Update `make_all_present` to invoke `make_kani_artifact "$root"`.
   - Update `run_body_to` to pass `KANI_RESULT="${SCEN_KANI_RESULT:-unknown}"`, `prepare_publish_env` to read `KANIF="$(env_value KANIF)"`, `run_publish` to pass `KANIF="$KANIF"`, and the runner loop `unset` lines in `main()` to include `SCEN_KANI_RESULT` and `KANIF`.
   - Update all 10 non-`make_all_present` manual-fixture tests (`t_baseline_missing`, `t_fuzz_missing`, `t_rotation_missing`, `t_baseline_legs_all_present`, `t_baseline_legs_one_missing`, `t_baseline_legs_partial`, `t_retry_no_config_falls_back_to_legacy`, `t_verus_missing`, `t_verus_proof_failure_non_infra`, `t_publish_zero_survivors_prev_exists`) to call `make_kani_artifact "$WORK/artifacts"`, preserving their exact `INFRA_MISSING` expectations.
   - Update `t_zero_artifacts` to assert `| kani-proof | unknown |`, `MISSING KANI SUMMARY (infra failure)`, `INFRA_MISSING` equal to `"baseline rotating fuzz verus kani"`, and `KANIF` equal to `""`.
   - Update `t_publish_zero_artifacts_prev_exists` to assert `INFRA_MISSING` equals `"baseline rotating fuzz verus kani"`.
   - Add and register the three new Kani test functions (`t_kani_missing`, `t_kani_proof_failure_non_infra`, `t_kani_table_row_placement`) specified under **Tests** below.
4. In `scripts/tests/assurance-workflow-shape-test.sh`:
   - Add `check_kani_proof_job` asserting workflow `env:` defines `KANI_VERSION:`, `KANI_RUST_TOOLCHAIN:`, and `KANI_X86_LINUX_SHA256:`, extracting the `kani-proof` job and verifying `components: llvm-tools, rustc-dev, rust-src, rustfmt`, `sha256sum -c`, `rust-toolchain-version`, `rustc-version`, `cache-targets: false`, `Cold-checkout assertion`, `art-kani-proof`, and `if-no-files-found: error`.
   - Add `check_report_needs_kani` extracting the `report` job and verifying `kani-proof` is on its `needs:` line and `KANI_RESULT: ${{ needs.kani-proof.result }}` appears in its `env:` block.
   - Register both checks in `main()`.
5. Confirm `AGENTS.md` and `flake.lock` were NOT modified, run both offline assurance test scripts, run the PyYAML parse check and local Kani pin-lockstep check, and run `nix develop -c bash scripts/gates-local.sh`.

**Tests:**
- `t_kani_missing` (`scripts/tests/assurance-report-body-test.sh`):
  - **setup:** Complete baseline (`make_mutants_toml` + 3 passing `make_baseline_leg`s), `make_rotating_artifact`, `make_fuzz_artifact`, `make_config_artifact`, and `make_verus_artifact`, with NO `art-kani-proof` directory.
  - **action:** Run `run_body "$WORK/artifacts"`.
  - **assert:** Exit status 0; body contains `## Kani bounded model checking` and `MISSING KANI SUMMARY (infra failure)`; `INFRA_MISSING` equals `"kani"`; `KANIF` equals `""`.
  - **command:** `bash scripts/tests/assurance-report-body-test.sh`
  - **expected:** Fails before Steps 2 and 3; passes after Step 3.
- `t_kani_proof_failure_non_infra` (`scripts/tests/assurance-report-body-test.sh`):
  - **setup:** Complete baseline (`make_mutants_toml` + 3 passing `make_baseline_leg`s), `make_rotating_artifact`, `make_fuzz_artifact`, `make_config_artifact`, `make_verus_artifact`, and `make_kani_failed_proof_artifact` (`status=FAIL`, `kani_exit=1`, failure excerpt), with `SCEN_KANI_RESULT=success`.
  - **action:** Run `run_body "$WORK/artifacts"`.
  - **assert:** Exit status 0; body contains `| kani-proof | success |`, `## Kani bounded model checking`, `status=FAIL`, `kani_exit=1`, and zero `MISSING` lines; `INFRA_MISSING` equals `""`.
  - **command:** `bash scripts/tests/assurance-report-body-test.sh`
  - **expected:** Fails before Steps 2 and 3; passes after Step 3.
- `t_kani_table_row_placement` (`scripts/tests/assurance-report-body-test.sh`):
  - **setup:** Empty `$WORK/artifacts` directory with `SCEN_BASE_RESULT=failure`, `SCEN_RETRY_RESULT=failure`, `SCEN_ROT_RESULT=success`, `SCEN_VERUS_RESULT=success`, `SCEN_KANI_RESULT=success`.
  - **action:** Run `run_body "$WORK/artifacts"` and inspect line adjacency in `## Tool jobs`.
  - **assert:** `| mutants-baseline-retry | failure |` directly follows `| mutants-baseline | failure |`, `| verus-proof | success |` directly follows `| mutants-rotating | success |`, and `| kani-proof | success |` directly follows `| verus-proof | success |`.
  - **command:** `bash scripts/tests/assurance-report-body-test.sh`
  - **expected:** Fails before Steps 2 and 3; passes after Step 3.
- `assurance_workflow_shape_kani_checks` (`scripts/tests/assurance-workflow-shape-test.sh` — `check_kani_proof_job` and `check_report_needs_kani`):
  - **setup:** Updated `.github/workflows/assurance-monthly.yml` and `scripts/tests/assurance-workflow-shape-test.sh`.
  - **action:** Run `bash scripts/tests/assurance-workflow-shape-test.sh`.
  - **assert:** Exits 0 with all 15 checks passing (13 existing checks including `check_cache_keys` plus `check_kani_proof_job` and `check_report_needs_kani`).
  - **command:** `bash scripts/tests/assurance-workflow-shape-test.sh`
  - **expected:** Fails before Steps 1 and 4; passes after Step 4.
- `local_yaml_and_kani_lockstep_check` (Workflow YAML syntax and pin-sync check):
  - **setup:** Completed `flake.nix` and `.github/workflows/assurance-monthly.yml`.
  - **action:** Parse `.github/workflows/assurance-monthly.yml` with PyYAML from the locked `nixpkgs` input (`python3.withPackages (ps: [ ps.pyyaml ])`), extract the `Kani pin lockstep` step's `run` block from `jobs.kani-proof.steps`, and execute that exact script with workflow `env:` populated.
  - **assert:** Workflow parses cleanly with `kani-proof` present in `jobs` and in `jobs.report.needs`; the workflow's own `Kani pin lockstep (flake.nix == CI pins)` step executes and exits 0 against `flake.nix` and `doc['env']`.
  - **command:** `nix shell --impure --expr '(import (builtins.getFlake (toString ./.)).inputs.nixpkgs { system = builtins.currentSystem; }).python3.withPackages (ps: [ ps.pyyaml ])' -c python3 -c "import os, pathlib, subprocess, yaml; doc = yaml.safe_load(pathlib.Path('.github/workflows/assurance-monthly.yml').read_text()); assert 'kani-proof' in doc['jobs']; assert 'kani-proof' in doc['jobs']['report']['needs']; step = next(s for s in doc['jobs']['kani-proof']['steps'] if 'Kani pin lockstep' in s.get('name', '')); env = {**os.environ, **{k: str(v) for k, v in doc['env'].items() if not str(v).startswith(chr(36) + '{{')}}; subprocess.run(['bash', '-euo', 'pipefail', '-c', step['run']], env=env, check=True); print('YAML + lockstep OK')"`
  - **expected:** Fails before Step 1; exits 0 and prints `YAML + lockstep OK` after Step 1.

**Acceptance:**
- `bash scripts/tests/assurance-report-body-test.sh` exits 0 with all 27 scenarios passing (`0 failed`).
- `bash scripts/tests/assurance-workflow-shape-test.sh` exits 0 with all 15 checks passing (`0 failed`).
- `.github/workflows/assurance-monthly.yml` passes PyYAML parsing and Kani pin-lockstep verification against `flake.nix`.
- `nix develop -c bash scripts/gates-local.sh` exits 0 (all workspace registry gates and applicable component lanes pass).
- `git diff flake.lock` and `git diff AGENTS.md` are both empty.

- [x] 1.3
