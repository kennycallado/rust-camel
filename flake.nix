{
  description = "rust-camel";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-26.05";
    nixpkgs-unstable.url = "github:nixos/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      nixpkgs,
      nixpkgs-unstable,
      crane,
      flake-utils,
      rust-overlay,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ (import rust-overlay) ];
        };

        pkgsUnstable = import nixpkgs-unstable {
          inherit system;
          overlays = [ (import rust-overlay) ];
        };

        craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;

        rustToolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [
            "rust-src"
            "rust-analyzer"
          ];
          targets = [
            "wasm32-wasip2"
          ];
        };

        # Nightly is for cargo-fuzz instrumented builds of the
        # workspace-excluded fuzz/ crate ONLY. The project itself stays on
        # stable (rustToolchain above); no gate or crate build uses nightly.
        # NOTE: nixpkgs cargo-fuzz is 0.13.1; CI pins 0.13.2 — the
        # 0.13.1→0.13.2 changelog shows no tmin/minimize changes.
        # Dated pin (bd rc-p957): nightly.latest is lock-pinned but
        # semantically moving — `nix flake update` bumps the rust-overlay
        # input and silently re-points "latest", breaking fuzz crash
        # reproduction (e_opus review 2026-09-01, tmin-prefix-fix: future
        # crashes must reproduce on the compiler that found them). The date
        # is bumped DELIBERATELY — only when a fuzz finding needs a newer
        # toolchain — never by a blind lock update. Lockstep clause
        # (rc-azd9a): any date bump MUST update the CI fuzz workflows
        # (fuzz-smoke.yml FUZZ_NIGHTLY, assurance-monthly.yml NIGHTLY) to
        # the same date in the same change — one nightly across local and
        # CI keeps crash repros portable. Enforced mechanically: fuzz-smoke
        # runs the nightly-lockstep check (flake date == CI date) on every
        # qualifying PR, assurance-monthly re-asserts it monthly.
        # 2026-09-24 is what the locked rust-overlay rev (ed34466c)
        # resolved "latest" to at pin time, so this changes nothing today;
        # it freezes tomorrow.
        fuzzNightly = pkgs.rust-bin.nightly."2026-09-24".minimal;

        # `cargo +nightly` needs a rustup-style proxy; rust-overlay toolchains
        # are real toolchains. The shim dispatches +nightly to fuzzNightly and
        # everything else to the stable toolchain. The PATH prepend inside the
        # nightly branch also routes cargo-fuzz's nested bare `cargo build`
        # and `rustc` (spawned via PATH, no toolchain arg) to nightly.
        # Wired via shellHook PATH prepend: inside mkShell the packages PATH
        # order is input order, and rustToolchain would shadow the shim.
        fuzzCargoShim = pkgs.runCommandLocal "fuzz-cargo-shim" { } ''
          mkdir -p $out/bin
          cat > $out/bin/cargo <<'EOF'
          #!/usr/bin/env bash
          if [ "$1" = "+nightly" ]; then
            shift
            export PATH="${fuzzNightly}/bin:$PATH"
            exec "${fuzzNightly}/bin/cargo" "$@"
          fi
          exec "${rustToolchain}/bin/cargo" "$@"
          EOF
          chmod +x $out/bin/cargo
        '';

        # Isolated Verus formal-verification toolchain (ADR-0107 Pilot 1).
        # Confined to devShells.verus so devShells.default, rustToolchain,
        # fuzzNightly, sccache, and flake.lock stay untouched.
        verusVersion = "0.2026.12.20.7c69201";
        verusRustVersion = "1.100.1";
        verusZ3Version = "4.16.0";
        verusSources = {
          x86_64-linux = {
            url = "https://github.com/verus-lang/verus/releases/download/release/${verusVersion}/verus-${verusVersion}-x86-linux.zip";
            sha256 = "eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365";
          };
          aarch64-linux = {
            url = "https://github.com/verus-lang/verus/releases/download/release/${verusVersion}/verus-${verusVersion}-arm64-linux.zip";
            sha256 = "56a7e8e065e86b8fb0532f5543c7290061f8c86b0788d15df8b6a8b1f22bb8aa";
          };
        };

        verusToolchain = pkgs.rust-bin.stable.${verusRustVersion}.default.override {
          extensions = [
            "rustc-dev"
            "llvm-tools"
          ];
        };

        verusBin =
          if verusSources ? ${system} then
            assert pkgs.lib.assertMsg (pkgs.z3.version == verusZ3Version)
              "verusZ3Version (${verusZ3Version}) must match locked nixpkgs pkgs.z3.version (${pkgs.z3.version})";
            pkgs.stdenv.mkDerivation {
              pname = "verus";
              version = verusVersion;
              src = pkgs.fetchurl {
                inherit (verusSources.${system}) url sha256;
              };
              dontConfigure = true;
              dontBuild = true;
              dontStrip = true;
              nativeBuildInputs = [
                pkgs.unzip
                pkgs.autoPatchelfHook
                pkgs.makeWrapper
              ];
              buildInputs = [
                verusToolchain
                pkgs.stdenv.cc.cc.lib
                pkgs.zlib
              ];
              appendRunpaths = [
                "${verusToolchain}/lib"
              ];
              installPhase = ''
                runHook preInstall
                mkdir -p "$out/libexec/verus" "$out/bin"
                cp -a . "$out/libexec/verus/"
                for bin in verus cargo-verus rust_verify z3; do
                  if [ -f "$out/libexec/verus/$bin" ]; then
                    chmod +x "$out/libexec/verus/$bin"
                  fi
                done
                makeWrapper "$out/libexec/verus/verus" "$out/bin/verus" \
                  --set-default VERUS_Z3_PATH "${pkgs.z3}/bin/z3" \
                  --set-default VERUS_USE_RUSTUP "0"
                makeWrapper "$out/libexec/verus/cargo-verus" "$out/bin/cargo-verus" \
                  --set-default VERUS_Z3_PATH "${pkgs.z3}/bin/z3" \
                  --set-default VERUS_USE_RUSTUP "0"
                runHook postInstall
              '';
            }
          else
            null;

        # Isolated Kani bounded model-checking toolchain (ADR-0107 Stage 0b-b).
        # Confined to devShells.kani so devShells.default, devShells.verus,
        # rustToolchain, fuzzNightly, sccache, and flake.lock stay untouched.
        kaniVersion = "0.68.0";
        kaniRustDate = "2026-08-21";
        kaniSources = {
          x86_64-linux = {
            url = "https://github.com/model-checking/kani/releases/download/kani-${kaniVersion}/kani-${kaniVersion}-x86_64-unknown-linux-gnu.tar.gz";
            sha256 = "32e2b484d73ede0bbf64a2cf0879c4259422497d8aec4ee67d448de9ae7843d3";
          };
          aarch64-linux = {
            url = "https://github.com/model-checking/kani/releases/download/kani-${kaniVersion}/kani-${kaniVersion}-aarch64-unknown-linux-gnu.tar.gz";
            sha256 = "0042d2688bf1550270def4a79c96aaeea138631818cb4ab5480120f2d51a942c";
          };
        };

        kaniToolchain = pkgs.rust-bin.nightly.${kaniRustDate}.default.override {
          extensions = [
            "llvm-tools"
            "rustc-dev"
            "rust-src"
            "rustfmt"
          ];
        };

        kaniBin =
          if kaniSources ? ${system} then
            pkgs.stdenv.mkDerivation {
              pname = "kani";
              version = kaniVersion;
              src = pkgs.fetchurl {
                inherit (kaniSources.${system}) url sha256;
              };
              dontConfigure = true;
              dontBuild = true;
              dontStrip = true;
              nativeBuildInputs = [
                pkgs.autoPatchelfHook
                pkgs.makeWrapper
              ];
              buildInputs = [
                kaniToolchain
                pkgs.stdenv.cc.cc.lib
                pkgs.zlib
              ];
              appendRunpaths = [
                "${kaniToolchain}/lib"
              ];
              installPhase = ''
                runHook preInstall
                mkdir -p "$out/libexec/kani" "$out/bin"
                cp -a . "$out/libexec/kani/"
                for f in "$out/libexec/kani/bin/"*; do
                  if [ -f "$f" ]; then
                    chmod +x "$f"
                  fi
                done
                ln -s "${kaniToolchain}" "$out/libexec/kani/toolchain"
                makeWrapper "$out/libexec/kani/bin/kani-driver" "$out/bin/cargo-kani" \
                  --argv0 cargo-kani \
                  --prefix PATH : "$out/libexec/kani/bin"
                makeWrapper "$out/libexec/kani/bin/kani-driver" "$out/bin/kani" \
                  --argv0 kani \
                  --prefix PATH : "$out/libexec/kani/bin"
                runHook postInstall
              '';
            }
          else
            null;

        src = craneLib.cleanCargoSource ./.;

        commonArgs = {
          inherit src;
          pname = "rust-camel";
          strictDeps = true;
          nativeBuildInputs = with pkgs; [ pkg-config ];
          buildInputs = with pkgs; [ libxml2 ];
          LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
          BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include";
        };

        cargoArtifacts = craneLib.buildDepsOnly commonArgs;

        rust-camel = craneLib.buildPackage (
          commonArgs
          // {
            inherit cargoArtifacts;
          }
        );
      in
      {
        checks = {
          inherit rust-camel;
          rust-camel-clippy = craneLib.cargoClippy (
            commonArgs
            // {
              inherit cargoArtifacts;
              cargoClippyExtraArgs = "--all-targets -- --deny warnings";
            }
          );
          rust-camel-doc = craneLib.cargoDoc (
            commonArgs
            // {
              inherit cargoArtifacts;
            }
          );
          rust-camel-fmt = craneLib.cargoFmt {
            inherit src;
          };
          rust-camel-nextest = craneLib.cargoNextest (
            commonArgs
            // {
              inherit cargoArtifacts;
              partitions = 1;
              partitionType = "count";
            }
          );
        };

        packages = {
          default = rust-camel;
          opencode = pkgsUnstable.opencode;
        };

        apps.default = flake-utils.lib.mkApp {
          drv = rust-camel;
        };

        devShells =
          {
            default = craneLib.devShell {
              inputsFrom = [ rust-camel ];
              packages = with pkgs; [
                rustToolchain
                cargo-audit
                cargo-watch
                cargo-edit
                bacon
                cargo-llvm-cov
                llvm
                sccache
                patchelf
                nix-ld
                pkg-config
                libxml2
                libclang
                mdbook
                python3
                pkgsUnstable.beads # agents memory
                pkgsUnstable.opencode
                pkgsUnstable.rdkafka
                (writeShellScriptBin "openspec" ''
                  exec npx @fission-ai/openspec@1.7.0 "$@"
                '')
                # Fuzz tooling: cargo-fuzz + nightly for instrumented builds of
                # the workspace-excluded fuzz/ crate only. The cargo shim itself
                # is activated by the shellHook PATH prepend below (see
                # fuzzCargoShim for why it cannot live in this list).
                pkgs.cargo-fuzz
                fuzzNightly
                # Mutation tooling: cargo-mutants from the locked nixpkgs
                # (27.1.0) == the version the mutants wrapper pins (schema and
                # exit codes match). Stable toolchain, no cargo shim needed
                # (unlike cargo-fuzz above).
                pkgs.cargo-mutants
              ];
              RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";
              LLVM_COV = "${pkgs.llvm}/bin/llvm-cov";
              LLVM_PROFDATA = "${pkgs.llvm}/bin/llvm-profdata";
              LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
              BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include";
              shellHook = ''
                export PATH="${fuzzCargoShim}/bin:$PATH"
                export RUSTC_WRAPPER=sccache
                if [ -d "/home/shared" ] && [ -w "/home/shared" ]; then
                  # Per-checkout lock isolation on the big partition:
                  # worktrees use their own $WT/target; the main checkout
                  # resolves ./target (symlink to the shared dir).
                  # CARGO_TARGET_DIR stays deliberately unset here.
                  # Export BEFORE start-server: the server caches its dir.
                  export SCCACHE_DIR="/home/shared/sccache"
                  export SCCACHE_CACHE_SIZE="40G"
                else
                  export CARGO_TARGET_DIR="$HOME/.cache/rust-camel-target"
                fi
                # Reuse a healthy sccache server so concurrent agents entering
                # `nix develop` do not kill in-flight compilations. Only restart
                # when the server is unreachable (stale socket / not running) or
                # points at a different SCCACHE_DIR.
                _sccache_ok=0
                if _sccache_stats="$(sccache --show-stats 2>/dev/null)"; then
                  if [ -z "''${SCCACHE_DIR:-}" ] || printf '%s\n' "$_sccache_stats" | grep -Fq "Local disk: \"$SCCACHE_DIR\""; then
                    _sccache_ok=1
                  fi
                fi
                if [ "$_sccache_ok" != "1" ]; then
                  sccache --stop-server 2>/dev/null || true
                  sccache --start-server >/dev/null 2>&1 || sccache --show-stats >/dev/null 2>&1 || true
                fi
                unset _sccache_ok _sccache_stats

                # JMS bridge: auto-detect native binary
                BRIDGE_BIN="$PWD/bridges/jms/build/native/jms-bridge"
                if [ -x "$BRIDGE_BIN" ]; then
                  export CAMEL_JMS_BRIDGE_BINARY_PATH="$BRIDGE_BIN"
                fi

                # XML bridge: auto-detect native binary
                XML_BRIDGE_BIN="$PWD/bridges/xml/build/native/xml-bridge"
                if [ -x "$XML_BRIDGE_BIN" ]; then
                  export CAMEL_XML_BRIDGE_BINARY_PATH="$XML_BRIDGE_BIN"
                fi

                # CXF bridge: auto-detect native binary
                CXF_BRIDGE_BIN="$PWD/bridges/cxf/build/native/cxf-bridge"
                if [ -x "$CXF_BRIDGE_BIN" ]; then
                  export CAMEL_CXF_BRIDGE_BINARY_PATH="$CXF_BRIDGE_BIN"
                fi

                if [ -t 1 ]; then
                  echo ""
                  echo "  rust-camel dev shell"
                  echo ""
                  if [ -x "$BRIDGE_BIN" ]; then
                    echo "  JMS bridge: ready"
                  else
                    echo "  JMS bridge: not built"
                    echo "    run: cargo xtask build-jms-bridge"
                  fi
                  if [ -x "$XML_BRIDGE_BIN" ]; then
                    echo "  XML bridge: ready"
                  else
                    echo "  XML bridge: not built"
                    echo "    run: cargo xtask build-xml-bridge"
                  fi
                  if [ -x "$CXF_BRIDGE_BIN" ]; then
                    echo "  CXF bridge: ready"
                  else
                    echo "  CXF bridge: not built"
                    echo "    run: cargo xtask build-cxf-bridge"
                  fi
                  echo ""
                fi
              '';
            };
          }
          // pkgs.lib.optionalAttrs (verusSources ? ${system}) {
            verus = pkgs.mkShell {
              packages = [
                verusToolchain
                verusBin
                pkgs.z3
                pkgs.cmake
                pkgs.pkg-config
                pkgs.libclang
                pkgs.python3
                pkgs.jq
              ];
              VERUS_Z3_PATH = "${pkgs.z3}/bin/z3";
              VERUS_USE_RUSTUP = "0";
              LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
              BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include";
              shellHook = ''
                unset RUSTC_WRAPPER
                if [ -f "$PWD/verification/Cargo.toml" ]; then
                  export CARGO_TARGET_DIR="$PWD/verification/target"
                else
                  export CARGO_TARGET_DIR="$HOME/.cache/rust-camel-verus-target"
                fi
              '';
            };
          }
          // pkgs.lib.optionalAttrs (kaniSources ? ${system}) {
            kani = pkgs.mkShell {
              packages = [
                kaniToolchain
                kaniBin
                pkgs.pkg-config
                pkgs.libclang
                pkgs.python3
                pkgs.jq
              ];
              LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
              BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include";
              shellHook = ''
                unset RUSTC_WRAPPER
                export CARGO_TARGET_DIR="$HOME/.cache/rust-camel-kani-target"
              '';
            };
          };
      }
    );
}
