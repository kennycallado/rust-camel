# Tasks: verus-pilot-replay-compaction

## Nix Toolchain and Workspace Isolation

### Task 1.1: Add isolated `devShells.verus` in `flake.nix`, exclude `verification/` from workspace, and ignore `/verification/target/`

**Covers spec requirements:**
- `Isolated devShells.verus in flake.nix` (Scenarios: Verus shell exposes pinned toolchain, verifier, and Z3 without sccache coupling; Default devShell and flake.lock remain undisturbed)
- `Workspace-excluded verification crate and unbounded Verus proofs` (Scenario: Workspace isolation and lockfile hygiene hold — root workspace exclusion and target ignore rules)

**Files:**
- `flake.nix` (modified)
- `Cargo.toml` (modified)
- `.gitignore` (modified)

**Steps:**
1. Record the pre-edit derivation path of `devShells.default` in the feature worktree by running `nix eval .#devShells.x86_64-linux.default.drvPath` so Step 7 can verify byte-for-byte identity of `devShells.default`. Do not edit `flake.lock`, `rustToolchain`, `fuzzNightly`, `fuzzCargoShim`, `commonArgs`, or `devShells.default`.
2. In `flake.nix`, inside the `let` block of `flake-utils.lib.eachDefaultSystem` (after `fuzzCargoShim`), add isolated Verus bindings:
   - Pin `verusVersion = "0.2026.12.20.7c69201";`, `verusRustVersion = "1.100.1";`, and `verusZ3Version = "4.16.0";`.
   - Define `verusSources` keyed by Linux systems using raw 64-hex `sha256` archive digests:
     - `x86_64-linux = { url = "https://github.com/verus-lang/verus/releases/download/release/${verusVersion}/verus-${verusVersion}-x86-linux.zip"; sha256 = "eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365"; };`
     - `aarch64-linux = { url = "https://github.com/verus-lang/verus/releases/download/release/${verusVersion}/verus-${verusVersion}-arm64-linux.zip"; sha256 = "56a7e8e065e86b8fb0532f5543c7290061f8c86b0788d15df8b6a8b1f22bb8aa"; };`
   - Define `verusToolchain = pkgs.rust-bin.stable.${verusRustVersion}.default.override { extensions = [ "rustc-dev" "llvm-tools" ]; };`.
   - Define `verusBin` (bound when `verusSources ? ${system}`) as a `pkgs.stdenv.mkDerivation`:
     - Assert `pkgs.lib.assertMsg (pkgs.z3.version == verusZ3Version) "verusZ3Version (${verusZ3Version}) must match locked nixpkgs pkgs.z3.version (${pkgs.z3.version})"`.
     - Set `src = pkgs.fetchurl { inherit (verusSources.${system}) url sha256; };` (raw-hex `.zip` verification matching CI `VERUS_X86_LINUX_SHA256`), with `dontConfigure = true; dontBuild = true; dontStrip = true;` (so `fixupPhase` preserves prebuilt `.so`/`.rlib` symbols while `autoPatchelfHook` patches ELF headers).
     - Set `nativeBuildInputs = [ pkgs.unzip pkgs.autoPatchelfHook pkgs.makeWrapper ];`, `buildInputs = [ verusToolchain pkgs.stdenv.cc.cc.lib pkgs.zlib ];`, and `appendRunpaths = [ "${verusToolchain}/lib" ];`.
     - Unpack the zip archive, copy the entire extracted Verus release directory contents (`verus`, `cargo-verus`, `rust_verify`, `vstd.vir`, `libvstd.rlib`, `libverus_*.rlib`, `libverus_*.so`, `version.json`, and sibling support files) into `$out/libexec/verus`, chmod executable binaries, and wrap `$out/libexec/verus/verus` and `$out/libexec/verus/cargo-verus` into `$out/bin/verus` and `$out/bin/cargo-verus` via `makeWrapper` with `--set-default VERUS_Z3_PATH "${pkgs.z3}/bin/z3"` (using `makeWrapper` rather than symlinks so `std::env::current_exe()` resolves inside `$out/libexec/verus` for co-located `vstd.vir` and `libverus_*.so` lookup).
3. In `flake.nix`, convert the `devShells.default = craneLib.devShell` attribute into `devShells = { default = craneLib.devShell` (keeping the entire `default` body verbatim without modifying a single package, env var, or `shellHook` line) merged via `// pkgs.lib.optionalAttrs (verusSources ? ${system}) { verus = pkgs.mkShell { /* options below */ }; };` where `devShells.verus`:
   - Includes `packages = [ verusToolchain verusBin pkgs.z3 pkgs.cmake pkgs.pkg-config pkgs.libclang pkgs.python3 pkgs.jq ];` (`pkgs.mkShell` supplies `stdenv.cc`; `cmake`, `pkg-config`, and `libclang` allow compiling `camel-core` -> `camel-auth` -> `jsonwebtoken` -> `aws-lc-sys` on NixOS for the differential oracle).
   - Sets `VERUS_Z3_PATH = "${pkgs.z3}/bin/z3";`, `LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";`, and `BINDGEN_EXTRA_CLANG_ARGS = "-isystem ${pkgs.glibc.dev}/include";`.
   - Sets `shellHook` to explicitly `unset RUSTC_WRAPPER` (clearing any inherited `RUSTC_WRAPPER=sccache` from a nested `devShells.default`) and isolate `CARGO_TARGET_DIR`: if `[ -f "$PWD/verification/Cargo.toml" ]`, export `CARGO_TARGET_DIR="$PWD/verification/target"`, else export `CARGO_TARGET_DIR="$HOME/.cache/rust-camel-verus-target"`.
4. In root `Cargo.toml`, under `[workspace].exclude` (immediately after `"fuzz"`), add a comment `# Verus formal verification crate: excluded to keep workspace crates vstd-free (ADR-0107).` and the entry `"verification",`.
5. In `.gitignore`, immediately after `/target-mutants/`, add `/verification/target/` so build artifacts inside `verification/target` stay untracked and retain a `target` path component skipped by repo-root `xtask` walkers.
6. Inspect the unpacked `$out/libexec/verus/version.json` inside `nix develop .#verus` to confirm its exact JSON schema (e.g. `.verus.version` and `.verus.toolchain`) and note the confirmed field paths for Task 1.3's lockstep check.
7. Run all Task 1.1 verification commands from the feature worktree root.

**Tests:**
- `verus_shell_pinned_versions_and_env` (Nix devShell check):
  - **setup:** Feature worktree with updated `flake.nix`, root `Cargo.toml`, and `.gitignore`.
  - **action:** Run `nix develop .#verus -c bash -c 'rustc --version && verus --version && cargo verus --help >/dev/null && cargo verus toolchain list | head -n 4 && "$VERUS_Z3_PATH" --version && z3 --version && printf "RUSTC_WRAPPER=%s\nCARGO_TARGET_DIR=%s\n" "${RUSTC_WRAPPER:-UNSET}" "$CARGO_TARGET_DIR"'`.
  - **assert:** `rustc` prints `1.100.1`; `verus --version` exits 0 and reports `0.2026.12.20.7c69201`; `cargo verus --help >/dev/null` and `cargo verus toolchain list` exit 0 (note: upstream `cargo-verus` 0.2026.12.20.7c69201 does not accept `--version`, exiting 2); `"$VERUS_Z3_PATH" --version` and `z3 --version` report `4.16.0`; `RUSTC_WRAPPER=UNSET`; `CARGO_TARGET_DIR` ends with `/verification/target` when `verification/Cargo.toml` exists or `/rust-camel-verus-target` before Task 1.2 creates `verification/Cargo.toml`, and never equals `./target`.
  - **command:** `nix develop .#verus -c bash -c 'rustc --version && verus --version && cargo verus --help >/dev/null && cargo verus toolchain list | head -n 4 && "$VERUS_Z3_PATH" --version && z3 --version && printf "RUSTC_WRAPPER=%s\nCARGO_TARGET_DIR=%s\n" "${RUSTC_WRAPPER:-UNSET}" "$CARGO_TARGET_DIR"'`
  - **expected:** Fails (`flake does not provide attribute devShells.*.verus`) before Step 3; passes after Step 3.
- `verus_shell_clears_nested_rustc_wrapper` (Nix devShell isolation check):
  - **setup:** Shell with `RUSTC_WRAPPER=sccache` exported in the parent environment.
  - **action:** Run `RUSTC_WRAPPER=sccache nix develop .#verus -c bash -c 'test -z "${RUSTC_WRAPPER:-}"'`.
  - **assert:** Command exits 0, proving `shellHook` clears inherited `RUSTC_WRAPPER`.
  - **command:** `RUSTC_WRAPPER=sccache nix develop .#verus -c bash -c 'test -z "${RUSTC_WRAPPER:-}"'`
  - **expected:** Fails before Step 3; passes after Step 3.
- `default_shell_darwin_eval_and_lock_unchanged` (Flake isolation check):
  - **setup:** Recorded pre-edit `devShells.x86_64-linux.default.drvPath` from Step 1.
  - **action:** Compare post-edit `nix eval .#devShells.x86_64-linux.default.drvPath`, evaluate Darwin attr names via `nix eval --json .#devShells.aarch64-darwin --apply builtins.attrNames`, and run `git diff flake.lock`.
  - **assert:** `devShells.x86_64-linux.default.drvPath` equals the Step 1 value byte-for-byte; `aarch64-darwin` evaluates cleanly to `["default"]` (no `verus` key and no evaluation error); `git diff flake.lock` outputs nothing.
  - **command:** `nix eval .#devShells.x86_64-linux.default.drvPath && nix eval --json .#devShells.aarch64-darwin --apply builtins.attrNames && test -z "$(git diff flake.lock)"`
  - **expected:** `devShells.default.drvPath` matches Step 1, Darwin outputs `["default"]`, and `flake.lock` diff is empty.
- `gitignore_passes_xtask_lint_ignore` (`xtask` lint check):
  - **setup:** Updated `.gitignore` containing `/verification/target/`.
  - **action:** Run `nix develop -c cargo xtask lint-ignore` in the feature worktree.
  - **assert:** Command exits 0 and prints `lint-ignore: OK (no violations)`.
  - **command:** `nix develop -c cargo xtask lint-ignore`
  - **expected:** Exits 0 after Step 5.

**Acceptance:**
- `nix develop .#verus -c verus --version` exits 0 and prints `0.2026.12.20.7c69201`.
- `nix develop .#verus -c cargo verus --help >/dev/null` and `nix develop .#verus -c cargo verus toolchain list` exit 0 (upstream `cargo-verus` 0.2026.12.20.7c69201 does not support `--version`).
- `nix develop .#verus -c z3 --version` and `nix develop .#verus -c bash -c '"$VERUS_Z3_PATH" --version'` both exit 0 and print `4.16.0`.
- `nix develop .#verus -c rustc --version` exits 0 and prints `1.100.1`.
- `RUSTC_WRAPPER=sccache nix develop .#verus -c bash -c 'test -z "${RUSTC_WRAPPER:-}"'` exits 0.
- `nix eval .#devShells.x86_64-linux.default.drvPath` matches the pre-edit derivation path identically, and `nix eval --json .#devShells.aarch64-darwin --apply builtins.attrNames` outputs `["default"]`.
- `git diff flake.lock` is empty.
- Root `Cargo.toml` lists `"verification"` in `[workspace].exclude`, `.gitignore` contains `/verification/target/`, and `nix develop -c cargo xtask lint-ignore` exits 0.

- [x] 1.1

## Verification Crate, Verus Proofs, and Differential Oracle

### Task 1.2: Implement excluded `verification/` crate, Verus Theorems 1 and 2, differential `proptest` oracle, Gate 4 refactor drill, and `verification/README.md`

**Covers spec requirements:**
- `Workspace-excluded verification crate and unbounded Verus proofs` (Scenarios: Verus verifies both unbounded theorems with zero errors; Workspace isolation and lockfile hygiene hold)
- `Differential proptest oracle binding verified exec code to camel-core` (Scenario: Differential oracle passes at least 10,000 cases under both toolchains)
- `Pilot 1 Go/No-Go local evaluation and Gate 4 refactor drill` (Scenario: Pilot 1 local scorecard and refactor drill are recorded reproducibly)

**Files:**
- `verification/Cargo.toml` (new)
- `verification/Cargo.lock` (new)
- `verification/src/lib.rs` (new)
- `verification/tests/differential_oracle.rs` (new)
- `verification/README.md` (new)
- `scripts/xtask/src/main.rs` (modified — only if `cargo verus verify` requires `use vstd::prelude::*;` inside `verification/src/lib.rs` for Verus macro expansion, adding `"vstd::prelude::*"` to `GLOB_IMPORT_ALLOW_LIST`; omit this file change if explicit `vstd` imports verify cleanly)

**Steps:**
1. Create `verification/Cargo.toml` with:
   - `[package]`: `name = "camel-verification"`, `version = "0.1.0"`, `edition = "2024"`, `rust-version = "1.97"`, `publish = false`, `license = "Apache-2.0"`.
   - `[package.metadata.verus]`: `verify = true`.
   - `[dependencies]`: `vstd = "=0.0.0-2026-12-20-0236"`.
   - `[dev-dependencies]`: `camel-core = { path = "../crates/camel-core", default-features = false }`, `proptest = "1"`.
2. Create `verification/src/lib.rs` with zero `.unwrap()`, zero `.expect()`, zero `unsafe`, and explicit imports (preferring explicit `vstd` item imports over glob imports; if Verus macro expansion strictly requires `use vstd::prelude::*;`, add `"vstd::prelude::*"` to `GLOB_IMPORT_ALLOW_LIST` in `scripts/xtask/src/main.rs` and run `nix develop -c cargo test -p xtask` plus `nix develop -c cargo xtask lint-glob-imports`). Inside a `verus!` block, define:
   - Pure integer-tagged model types matching `crates/camel-core/src/lifecycle/domain/{route_runtime,runtime_event,replay}.rs` 1-to-1:
     - `pub type RouteId = u64;` and `pub type ErrorTag = u64;`
     - 7-variant `pub enum ModelState { Registered, Starting, Started, Suspended, Stopping, Stopped, Failed(ErrorTag) }`
     - 7-variant `pub enum ModelStatusLabel { Registered, Starting, Started, Suspended, Stopping, Stopped, Failed }`
     - 7-variant `pub enum ModelCommand { Start, Stop, Suspend, Resume, Reload, Fail(ErrorTag), Remove }`
     - 9-variant `pub enum ModelEvent { RouteRegistered { route_id: RouteId }, RouteStartRequested { route_id: RouteId }, RouteStarted { route_id: RouteId }, RouteFailed { route_id: RouteId, error: ErrorTag }, RouteStopped { route_id: RouteId }, RouteSuspended { route_id: RouteId }, RouteResumed { route_id: RouteId }, RouteReloaded { route_id: RouteId }, RouteRemoved { route_id: RouteId } }`
     - `pub struct ModelAggregate { pub route_id: RouteId, pub state: ModelState, pub version: u64 }`
     - `pub enum ModelLiveStep { Command(ModelCommand), BeginStart, ConfirmStart, Fail(ErrorTag) }`
     - `pub enum ModelGenerationOp { Register, Step(ModelLiveStep) }`
     - `pub struct ModelReplayState { pub routes: Vec<(RouteId, ModelAggregate)>, pub statuses: Vec<(RouteId, ModelStatusLabel)>, pub recovered: Vec<RouteId> }` with `View` projecting to ghost `SpecReplayState { pub routes: Map<RouteId, ModelAggregate>, pub statuses: Map<RouteId, ModelStatusLabel>, pub recovered: Set<RouteId> }` (maintaining unique-key associative lists so exec operations match map/set semantics and compile under ghost-erasure for the differential oracle).
     - `pub struct ModelCompactCutoffs { pub last_removed_seq: Vec<(RouteId, u64)>, pub last_registered_seq: Vec<(RouteId, u64)> }` with `View` projecting to ghost `SpecCompactCutoffs { pub last_removed_seq: Map<RouteId, u64>, pub last_registered_seq: Map<RouteId, u64> }`.
   - Verified `exec` functions with `ensures` clauses refining their corresponding `spec fn` mirrors:
     - `pub fn model_event_route_id(event: ModelEvent) -> RouteId`
     - `pub fn model_state_label(state: ModelState) -> ModelStatusLabel`
     - `pub fn model_state_from_event(event: ModelEvent) -> Option<ModelState>`
     - `pub fn model_apply_route_event(current: Option<(ModelState, u64)>, event: ModelEvent) -> Option<(ModelState, u64)>` (mirroring `replay.rs:18-46`: `RouteRegistered` resets to `(Registered, 0)`, `RouteRemoved` returns `None`, `RouteStarted` from `Some(Starting)` keeps `version`, all other events advance `version` with `saturating_add(1)` from `current_version` or `0` when `None`)
     - `pub fn model_replay_step(state: &mut ModelReplayState, event: ModelEvent)` and `pub fn model_replay_log(events: &[ModelEvent]) -> ModelReplayState`
     - `pub fn model_compact_cutoffs(entries: &[(u64, ModelEvent)]) -> ModelCompactCutoffs` and `pub fn model_compact_entries(entries: &[(u64, ModelEvent)]) -> Vec<(u64, ModelEvent)>`
     - `pub fn model_register(route_id: RouteId) -> (ModelAggregate, Vec<ModelEvent>)`
     - `pub fn model_apply_command(agg: &mut ModelAggregate, cmd: ModelCommand) -> Result<Vec<ModelEvent>, ()>` (mirroring `route_runtime.rs:110-196` including idempotent empty-event no-ops with zero version bump and `u64::MAX` saturation)
     - `pub fn model_begin_start(agg: &mut ModelAggregate) -> Result<Vec<ModelEvent>, ()>` (mirroring `route_runtime.rs:202-227`)
     - `pub fn model_confirm_start(agg: &mut ModelAggregate) -> Result<Vec<ModelEvent>, ()>` (mirroring `route_runtime.rs:231-254`)
     - `pub fn model_fail(agg: &mut ModelAggregate, error: ErrorTag) -> Vec<ModelEvent>` (mirroring `route_runtime.rs:259-271`)
   - Two unbounded Verus theorem groups in `verification/src/lib.rs`:
     - **Theorem 1 (`lemma_replay_domain_invariant` and `lemma_compaction_replay_equivalence`):**
       - `spec fn spec_events(entries: Seq<(u64, ModelEvent)>) -> Seq<ModelEvent>`: maps each `(seq, event)` pair in `entries` to its `event` component.
       - `spec fn spec_strictly_ascending(entries: Seq<(u64, ModelEvent)>) -> bool`: `forall|i: int, j: int| 0 <= i < j < entries.len() ==> entries[i].0 < entries[j].0`.
       - `proof fn lemma_replay_domain_invariant(events: Seq<ModelEvent>)`: proves inductively that `let s = spec_replay_log(events); s.routes.dom() =~= s.statuses.dom() && s.routes.dom() =~= s.recovered` (and every `r` in `s.routes.dom()` satisfies `s.statuses[r] == spec_state_label(s.routes[r].state)`).
       - `proof fn lemma_compaction_replay_equivalence(entries: Seq<(u64, ModelEvent)>)`: under `requires spec_strictly_ascending(entries)`, proves inductively over unbounded `entries` that `spec_replay_log(spec_events(spec_compact_entries(entries))) =~= spec_replay_log(spec_events(entries))` on `(routes, statuses, recovered)` (proving per-route decoupling and showing that any entry dropped by `last_removed_seq` or `last_registered_seq` strictly precedes a later `RouteRemoved` or `RouteRegistered` reset for that same route).
     - **Theorem 2 (`lemma_live_single_step_replay_parity` and `lemma_live_sequence_replay_parity`):**
       - Model `Remove` as terminal for a live aggregate generation (`spec_apply_live_step(agg, step)` returns `Option<(Option<ModelAggregate>, Seq<ModelEvent>)>`: `None` for invalid transition, `Some((Some(next_agg), evs))` for non-removing transitions, and `Some((None, seq![RouteRemoved { route_id: agg.route_id }]))` for valid `Remove`).
       - (a) `proof fn lemma_live_single_step_replay_parity(agg: ModelAggregate, step: ModelLiveStep)`: for arbitrary `(agg.state, agg.version: u64)` (symbolically covering `u64::MAX` saturation, `Stopping`, idempotent no-ops returning `Seq::empty()` with zero version bump, two-phase `BeginStart`/`ConfirmStart`, `Fail`, and terminal `Remove`), whenever `spec_apply_live_step(agg, step) == Some((next_opt, evs))`, folding `spec_apply_route_event` over `evs` from `Some((agg.state, agg.version))` equals `match next_opt { Some(next) => Some((next.state, next.version)), None => None }`.
       - (b) `proof fn lemma_live_sequence_replay_parity(route_id: RouteId, ops: Seq<ModelGenerationOp>)`: over arbitrary sequences of `Register` (starting a fresh generation at `(Registered, 0)`) and live steps applied only while the generation is active (with `Remove` ending the generation until a subsequent `Register`), proves inductively that `spec_replay_log(emitted).routes` maps `route_id` to `Some(live_agg)` when active and omits `route_id` when removed, with matching `statuses` and `recovered`.
3. Verify the proof-to-code budget on `verification/src/lib.rs`: count all non-blank, non-comment (`//`, `///`, `//!`, and `/* */` block comments) lines belonging to `spec fn`, `proof fn`, `requires`/`ensures`/`decreases`/`invariant` contracts, `proof` blocks, and `assert` statements using an explicit Python 3 script, confirming the ADR-0107 normative ratio is `<= 6:1` against the actual modeled pure core (`399 LOC` across `replay.rs` 130 + `route_runtime.rs` 241 + `runtime_event.rs` 28) and `<= 6:1` even against `replay.rs` alone (`130 LOC`), while transparently recording the comparison against ADR-0107's pre-extraction `~60 LOC` / `~360 lines` estimate in `verification/README.md`.
4. Create `verification/tests/differential_oracle.rs` using explicit non-glob imports (`camel_core::lifecycle_replay_core::{CompactCutoffs, ReplayState, apply_route_event, compact_cutoffs, compact_entries, replay_log, replay_step}`, `camel_core::{RouteLifecycleCommand, RouteRuntimeAggregate, RouteRuntimeState, RuntimeEvent}`, `camel_verification::*` replaced by explicit item list, `proptest::collection::vec`, `proptest::prelude::{ProptestConfig, Strategy, any, prop_assert, prop_assert_eq, prop_oneof, proptest}`, `proptest::test_runner::FileFailurePersistence`), zero `.unwrap()`, zero `.expect()`, zero `unsafe`, and `fn oracle_proptest_config() -> ProptestConfig` setting `cases: 10_000` and `failure_persistence: Some(Box::new(FileFailurePersistence::Off))`. Implement:
   - Translation helpers mapping `RouteId` -> `format!("r{id}")`, `ErrorTag` -> `format!("e{tag}")`, `ModelState` <-> `RouteRuntimeState`, `ModelStatusLabel` -> `&'static str`, `ModelCommand` -> `RouteLifecycleCommand`, `ModelEvent` -> `RuntimeEvent`, and comparing `ModelReplayState` against `ReplayState` on `(routes, statuses, recovered)` plus `ModelCompactCutoffs` against `CompactCutoffs`.
   - The four tests specified under **Tests** below (`prop_compaction_and_replay_differential_oracle`, `prop_live_aggregate_sequence_differential_oracle`, `prop_single_step_arbitrary_state_and_u64_max_oracle`, and `u64_max_and_stopping_boundary_unit_checks`).
5. Generate and commit `verification/Cargo.lock` by running `nix develop .#verus -c cargo metadata --format-version 1 --manifest-path verification/Cargo.toml > /dev/null`, then confirm `nix develop .#verus -c cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml > /dev/null` exits 0 with clean lockfile hygiene.
6. Warm `vstd` dependencies once and then run 3 consecutive forced re-verification runs of `camel-verification` inside `nix develop .#verus`:
   - `nix develop .#verus -c bash -c 'set -euo pipefail; cargo verus verify --manifest-path verification/Cargo.toml > /dev/null; prev=""; for i in 1 2 3; do cargo clean -p camel-verification --manifest-path verification/Cargo.toml; t0=$(date +%s%3N); out=$(cargo verus verify --manifest-path verification/Cargo.toml 2>&1); t1=$(date +%s%3N); ms=$((t1-t0)); res=$(printf "%s\n" "$out" | grep "verification results::" | tail -n 1); echo "run=$i ms=$ms $res"; test "$ms" -lt 30000; printf "%s\n" "$res" | grep -Fq "0 errors"; ! printf "%s\n" "$out" | grep -iFq "rlimit"; if [ -n "$prev" ]; then test "$res" = "$prev"; fi; prev="$res"; done'`
   - Confirm each run re-verifies `camel-verification` cleanly (without rebuilding `vstd` or hitting a cached no-op) in `<30s` with identical `verification results:: N verified, 0 errors` lines and zero `rlimit` warnings.
   - Run `nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml` AND `nix develop -c env CARGO_TARGET_DIR="$PWD/verification/target" cargo test --manifest-path verification/Cargo.toml` to verify `>= 10,000` cases pass under both `devShells.verus` (`rustc 1.100.1`) and standard workspace Rust (`devShells.default`), with zero `proptest-regressions` files written.
7. Execute the scripted **Gate 4 contract-preserving refactor drill**:
   - After the 3 green runs in Step 6, perform a concrete contract-preserving refactor in `verification/src/lib.rs`: extract the version-advance logic of `model_apply_route_event` and `spec_apply_route_event` into dedicated helpers `model_next_version(current_state: Option<ModelState>, current_version: u64, event: ModelEvent) -> u64` and `spec_next_version(current_state: Option<ModelState>, current_version: u64, event: ModelEvent) -> u64`, and reorder the non-`RouteRegistered`/non-`RouteRemoved` match arms without changing behavior.
   - Re-run `nix develop .#verus -c cargo verus verify --manifest-path verification/Cargo.toml` and count the exact number of proof-repair edits needed to restore 0 errors (`<= 2` iterations required by ADR-0107 Gate 4), then re-run `cargo test --manifest-path verification/Cargo.toml` and re-confirm the 3 consecutive `<30s` determinism runs and `<= 6:1` proof+spec+contract ratio (against both the `399 LOC` modeled core and `130 LOC` `replay.rs`) on the final `verification/src/lib.rs`.
8. Write `verification/README.md` (English prose) documenting:
   - Purpose, ADR-0107 scope, and local commands (`nix develop .#verus -c cargo verus verify --manifest-path verification/Cargo.toml`, `cargo test --manifest-path verification/Cargo.toml`, `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`).
   - Version-pin lockstep instructions listing all five synchronized pins (`flake.nix`, `.github/workflows/assurance-monthly.yml`, `verification/Cargo.toml`, release `version.json`, and `z3`).
   - Transparent proof-to-code line-counting methodology including the exact Python 3 counting command, exact measured proof+spec+contract line count, and all three computed ratios (`<= 6:1` against the `399 LOC` actual modeled pure core `replay.rs` 130 + `route_runtime.rs` 241 + `runtime_event.rs` 28, `<= 6:1` against `replay.rs` alone at `130 LOC`, plus transparent comparison against ADR-0107's pre-extraction `~60 LOC` / `~360 lines` estimate).
   - Complete local Pilot 1 Go/No-Go scorecard table with measured wall-clock timings for all 3 consecutive runs (`<30s`), identical verified/error counts (`0 errors`, `0 rlimit` exhaustions), differential oracle pass count (`>= 10,000` sequences in both toolchains), proof-to-code ratio (`<= 6:1`), and the Gate 4 refactor drill summary (before/after refactor description and observed repair iteration count `<= 2`).
   - Explicit statement that CI Gate 2 (3 consecutive `workflow_dispatch` runs of `assurance-monthly.yml` on `ubuntu-latest`) executes after merge to `main` to finalize the Pilot 1 Go/No-Go verdict.

**Tests:**
- `verus_verify_theorems_1_and_2_determinism` (Verus formal proof suite in `verification/src/lib.rs`):
  - **setup:** Complete `verification/Cargo.toml`, `verification/Cargo.lock`, and `verification/src/lib.rs` with Theorems 1 and 2 and exec-to-spec refinement contracts.
  - **action:** Warm `vstd` dependencies once, then execute 3 consecutive runs inside `nix develop .#verus` where each iteration runs `cargo clean -p camel-verification --manifest-path verification/Cargo.toml` before timing `cargo verus verify --manifest-path verification/Cargo.toml`, capturing stdout/stderr and the `verification results::` line.
  - **assert:** All 3 runs exit 0 in `<30s` (`ms < 30000`) with identical `verification results:: N verified, 0 errors` lines and zero `rlimit` warnings.
  - **command:** `nix develop .#verus -c bash -c 'set -euo pipefail; cargo verus verify --manifest-path verification/Cargo.toml > /dev/null; prev=""; for i in 1 2 3; do cargo clean -p camel-verification --manifest-path verification/Cargo.toml; t0=$(date +%s%3N); out=$(cargo verus verify --manifest-path verification/Cargo.toml 2>&1); t1=$(date +%s%3N); ms=$((t1-t0)); res=$(printf "%s\n" "$out" | grep "verification results::" | tail -n 1); echo "run=$i ms=$ms $res"; test "$ms" -lt 30000; printf "%s\n" "$res" | grep -Fq "0 errors"; ! printf "%s\n" "$out" | grep -iFq "rlimit"; if [ -n "$prev" ]; then test "$res" = "$prev"; fi; prev="$res"; done'`
  - **expected:** Fails (`verification/Cargo.toml` missing) before Step 2; passes after Step 2 and stays green after Step 7 refactor drill.
- `prop_compaction_and_replay_differential_oracle` (`verification/tests/differential_oracle.rs`):
  - **setup:** `ProptestConfig` with `cases: 10_000` and `FileFailurePersistence::Off`; generates multi-route logs of `(u64, ModelEvent)` with strictly ascending sequence numbers (positive deltas `1u64..=100`, route IDs `0u64..6`, error tags `0u64..4`, length `0..=40`).
  - **action:** Run `model_compact_cutoffs` vs `compact_cutoffs`, `model_compact_entries` vs `compact_entries`, and `model_replay_log` vs `replay_log` on both raw and compacted event slices.
  - **assert:** Cutoffs, compacted sequence-number lists, compacted event lists, and replayed `(routes, statuses, recovered)` match identically between `camel_verification` and `camel_core`; `replay_log(compacted) == replay_log(raw)`; and `dom(routes) == dom(statuses) == recovered`.
  - **command:** `nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml prop_compaction_and_replay_differential_oracle`
  - **expected:** Fails to compile before Step 4; passes 10,000 cases after Step 4.
- `prop_live_aggregate_sequence_differential_oracle` (`verification/tests/differential_oracle.rs`):
  - **setup:** `ProptestConfig` with `cases: 10_000` and `FileFailurePersistence::Off`; generates multi-generation sequences rooted at `Register` combining `Start`, `Stop`, `Suspend`, `Resume`, `Reload`, `Fail(tag)`, `Remove`, `BeginStart`, `ConfirmStart`, and `FailMethod(tag)` (length `1..=40`), enforcing terminal `Remove` (re-`Register` required before further steps on that route).
  - **action:** Apply each step simultaneously to `ModelAggregate` and `RouteRuntimeAggregate`, accumulating emitted events and comparing `Ok`/`Err` verdicts, emitted event vectors, `(state, version)`, and final `model_replay_log` vs `replay_log`.
  - **assert:** Every step verdict, emitted event list, live `(state, version)`, and replayed state (`Some((state, version))` when active, `None` when removed) match identically with zero divergences.
  - **command:** `nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml prop_live_aggregate_sequence_differential_oracle`
  - **expected:** Fails to compile before Step 4; passes 10,000 cases after Step 4.
- `prop_single_step_arbitrary_state_and_u64_max_oracle` (`verification/tests/differential_oracle.rs`):
  - **setup:** `ProptestConfig` with `cases: 10_000` and `FileFailurePersistence::Off`; generates arbitrary `ModelState` (all 7 variants including `Stopping`), `version: u64` weighted toward `0`, `1`, `u64::MAX - 2`, `u64::MAX - 1`, `u64::MAX`, plus arbitrary `u64`, and `ModelLiveStep`.
  - **action:** Construct `ModelAggregate` and `RouteRuntimeAggregate::from_snapshot`, execute the live step on both, and fold `model_apply_route_event` / `apply_route_event` over emitted events.
  - **assert:** Verdicts (`Ok`/`Err`), emitted events, post-step `(state, version)`, and single-step replay parity (`Some((state, version))` for non-removing steps, `None` for `Remove`) match identically across all 10,000 cases.
  - **command:** `nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml prop_single_step_arbitrary_state_and_u64_max_oracle`
  - **expected:** Fails to compile before Step 4; passes 10,000 cases after Step 4.
- `u64_max_and_stopping_boundary_unit_checks` (`verification/tests/differential_oracle.rs`):
  - **setup:** Deterministic matrix of all 7 `ModelState` variants at `version = u64::MAX` crossed with all 7 `ModelCommand` variants plus `BeginStart`, `ConfirmStart`, and `Fail(1)`.
  - **action:** Execute every combination on `ModelAggregate` and `RouteRuntimeAggregate::from_snapshot` and replay emitted events through `apply_route_event`.
  - **assert:** Zero arithmetic overflows, exact parity between `camel_verification` and `camel_core` on every cell, idempotent no-ops emit `[]` with unchanged `version`, and `Remove` yields `None` on replay.
  - **command:** `nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml u64_max_and_stopping_boundary_unit_checks`
  - **expected:** Fails to compile before Step 4; passes after Step 4.
- `differential_oracle_standard_toolchain_compatibility` (Dual-toolchain oracle test):
  - **setup:** Completed `verification/` crate and committed `verification/Cargo.lock`.
  - **action:** Run `nix develop -c env CARGO_TARGET_DIR="$PWD/verification/target" cargo test --manifest-path verification/Cargo.toml` under the workspace's standard Rust toolchain.
  - **assert:** All 4 tests (`>= 10,000` cases per property) pass cleanly and `find verification -name 'proptest-regressions'` outputs nothing.
  - **command:** `nix develop -c env CARGO_TARGET_DIR="$PWD/verification/target" cargo test --manifest-path verification/Cargo.toml && test -z "$(find verification -name 'proptest-regressions')"`
  - **expected:** Fails before Step 4; passes after Step 4.

**Acceptance:**
- 3 consecutive runs of `nix develop .#verus -c cargo verus verify --manifest-path verification/Cargo.toml` exit 0 in `<30s` each with identical verified counts, `0 errors`, and zero `rlimit` exhaustion.
- `nix develop .#verus -c cargo test --manifest-path verification/Cargo.toml` and `nix develop -c env CARGO_TARGET_DIR="$PWD/verification/target" cargo test --manifest-path verification/Cargo.toml` both exit 0 with `>= 10,000` cases per property and zero `proptest-regressions` files created.
- `nix develop .#verus -c cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml > /dev/null` exits 0 without modifying `verification/Cargo.lock`.
- Proof+spec+contract non-blank, non-comment ratio in `verification/src/lib.rs` is `<= 6:1` against the actual modeled pure core (`399 LOC` across `replay.rs` 130 + `route_runtime.rs` 241 + `runtime_event.rs` 28) and `<= 6:1` even against `replay.rs` alone (`130 LOC`), with all three ratios (including comparison to ADR-0107's pre-extraction `~60 LOC` / `~360 lines` estimate) verified by the Python 3 counting command documented in `verification/README.md`.
- Gate 4 scripted contract-preserving refactor drill completed with `<= 2` proof-repair iterations and recorded in `verification/README.md`, alongside the explicit post-merge CI Gate 2 plan.
- Zero `vstd` dependencies or `verus!` blocks appear anywhere under `crates/` or `scripts/` (`rg 'vstd|verus!' crates/ scripts/` returns only `GLOB_IMPORT_ALLOW_LIST` if added to `scripts/xtask/src/main.rs`, and zero matches under `crates/`).
- Workspace lints pass in `nix develop`: `cargo xtask lint-unwrap`, `cargo xtask lint-unsafe-safety`, `cargo xtask lint-glob-imports`, `cargo xtask lint-secrets`, `cargo xtask lint-log-levels`, `cargo xtask lint-log-redaction`, `cargo xtask lint-publish-cycles`, `cargo xtask lint-ignore`, and (if `scripts/xtask/src/main.rs` was modified) `cargo test -p xtask`.

- [x] 1.2

## Non-Blocking Monthly CI and Assurance Report

### Task 1.3: Wire non-blocking `verus-proof` job into `assurance-monthly.yml`, integrate Verus into `assurance-report-body.sh`, and update offline assurance test suites

**Covers spec requirements:**
- `Non-blocking monthly CI leg and assurance report integration` (Scenarios: Proof or oracle failure produces issue evidence without failing the workflow; Infrastructure drift or missing Verus artifact triggers an infra failure; Offline assurance test suites validate Verus report and workflow shape)

**Files:**
- `.github/workflows/assurance-monthly.yml` (modified)
- `scripts/assurance-report-body.sh` (modified)
- `scripts/tests/assurance-report-body-test.sh` (modified)
- `scripts/tests/assurance-workflow-shape-test.sh` (modified)

**Steps:**
1. In `.github/workflows/assurance-monthly.yml`:
   - Update the top header comment to note the parallel `verus-proof` job alongside `fuzz-deep`, `mutants-baseline`, and `mutants-rotating`.
   - Under workflow-level `env:`, add the five Verus pins:
     - `VERUS_VERSION: "0.2026.12.20.7c69201"`
     - `VERUS_RUST_VERSION: "1.100.1"`
     - `VERUS_Z3_VERSION: "4.16.0"`
     - `VERUS_VSTD_VERSION: "0.0.0-2026-12-20-0236"`
     - `VERUS_X86_LINUX_SHA256: "eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365"`
   - Add parallel job `verus-proof` (`runs-on: ubuntu-latest`, `timeout-minutes: 60`) before `report` with these ordered steps:
     1. `actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1`
     2. `dtolnay/rust-toolchain@4cda84d5c5c54efe2404f9d843567869ab1699d4` with `toolchain: ${{ env.VERUS_RUST_VERSION }}` and `components: rustc-dev, llvm-tools`.
     3. `Verus pin lockstep (flake.nix + verification/Cargo.toml == CI pins)` (infra gate — fails job on mismatch): extract `verusVersion`, `verusRustVersion`, `verusZ3Version`, and `x86_64-linux` `sha256` from `flake.nix` and the exact `vstd` pin (`vstd = "=0.0.0-2026-12-20-0236"`) from `verification/Cargo.toml` (using `python3` or `grep`/`sed` with explicit non-empty checks) and assert exact equality with `VERUS_VERSION`, `VERUS_RUST_VERSION`, `VERUS_Z3_VERSION`, `VERUS_X86_LINUX_SHA256`, and `VERUS_VSTD_VERSION`.
     4. `Verification lockfile drift check` (infra gate — fails job on drift): run `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml > /dev/null`.
     5. `id: cache-verus` using `actions/cache@55cc8345863c7cc4c66a329aec7e433d2d1c52a9 # v6.1.0` with `path: ${{ runner.temp }}/verus-bin` and `key: verus-bin-${{ env.VERUS_VERSION }}-${{ env.VERUS_X86_LINUX_SHA256 }}-${{ runner.os }}` (no `matrix` token in any cache key).
     6. `Download, verify SHA-256, and unpack Verus` (`if: steps.cache-verus.outputs.cache-hit != 'true'`; infra gate — fails job on download or checksum error): download `https://github.com/verus-lang/verus/releases/download/release/${VERUS_VERSION}/verus-${VERUS_VERSION}-x86-linux.zip` to `"$RUNNER_TEMP/verus.zip"`, run `printf '%s  %s\n' "$VERUS_X86_LINUX_SHA256" "$RUNNER_TEMP/verus.zip" | sha256sum -c -`, unpack into `"$RUNNER_TEMP/verus-unpack"`, and move the extracted directory contents into `"$RUNNER_TEMP/verus-bin"`.
     7. `Expose Verus on PATH + verify archive version.json and bundled Z3` (infra gate — fails job on mismatch, runs on cache hit and miss): append `"$RUNNER_TEMP/verus-bin"` to `"$GITHUB_PATH"` and export `PATH="$RUNNER_TEMP/verus-bin:$PATH"`; parse `"$RUNNER_TEMP/verus-bin/version.json"` with `jq` (`.verus.version` and `.verus.toolchain`, verified in Task 1.1 Step 6) to assert `.verus.version == "$VERUS_VERSION"` and `.verus.toolchain` contains `"$VERUS_RUST_VERSION"`; run `"$RUNNER_TEMP/verus-bin/z3" --version` and assert `grep -Fq "$VERUS_Z3_VERSION"`; run `verus --version`, `cargo verus --help >/dev/null`, and `cargo verus toolchain list | grep -Fq "$VERUS_VERSION"`.
     8. `Swatinem/rust-cache@eedcf2fb1c22f010a0eb66b92f378c110977f266 # v2` with `cache-targets: false`.
     9. `Linked worktree for verification runs`: run `mkdir -p "$RUNNER_TEMP/verus-evidence"` and `git worktree add "$RUNNER_TEMP/verus-wt" HEAD`.
     10. `Run Verus proofs and differential proptest oracle (anti-obstruction)`: inside `"$RUNNER_TEMP/verus-wt"` with `CARGO_TARGET_DIR="$RUNNER_TEMP/verus-target"`, guard every command capture against GitHub Actions' default `bash -e` (matching `fuzz-deep` in `assurance-monthly.yml:147-156`): run `verify_ec=0; cargo verus verify --manifest-path verification/Cargo.toml > "$RUNNER_TEMP/verus-evidence/verus-verify.log" 2>&1 || verify_ec=$?` (measuring `verify_secs`), run `oracle_ec=0; cargo test --manifest-path verification/Cargo.toml > "$RUNNER_TEMP/verus-evidence/oracle-test.log" 2>&1 || oracle_ec=$?` (measuring `oracle_secs`), guard every excerpt extraction `grep` with `|| true` when collecting the `verification results::` line and up to 20 error/rlimit/failure lines, write `"$RUNNER_TEMP/verus-evidence/verus-summary.txt"`, and end with `exit 0` (findings never fail the job).
     11. `Cold-checkout assertion` (`if: always()`): `if [ -d ./target ]; then echo "./target created in checkout"; exit 1; fi`.
     12. `Upload Verus evidence` (`if: always()`): `actions/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9 # v7.0.2` with `name: art-verus-proof`, `retention-days: 90`, `if-no-files-found: error`, and paths `"${{ runner.temp }}/verus-evidence/verus-summary.txt"`, `"${{ runner.temp }}/verus-evidence/verus-verify.log"`, and `"${{ runner.temp }}/verus-evidence/oracle-test.log"`.
   - In the `report` job:
     - Update `needs:` to `[fuzz-deep, mutants-baseline, mutants-baseline-retry, mutants-rotating, verus-proof]`.
     - Add `VERUS_RESULT: ${{ needs.verus-proof.result }}` under `env:`.
2. In `scripts/assurance-report-body.sh`:
   - Document `VERUS_RESULT (unknown)` in the header comment and initialize `VERUS_RESULT="${VERUS_RESULT:-unknown}"` alongside `ROT_RESULT`.
   - Lookup Verus evidence via `VERUSF="$(find_artifact art-verus-proof verus-summary.txt)"` alongside `FUZZF`.
   - In the `## Tool jobs` Markdown table, emit `printf '| verus-proof | %s |\n' "$VERUS_RESULT"` strictly AFTER `printf '| mutants-rotating | %s |\n' "$ROT_RESULT"` (preserving `| mutants-baseline-retry |` directly after `| mutants-baseline |`).
   - After the `for pair in "baseline:${BASE_DOC}" "rotating:${OUT_ROT}"` loop and before `## Triage checklist (dedup is mandatory)`, add:
     ```bash
     printf '## Verus formal verification\n'
     printf '\n'
     printf '```\n'
     if is_present "$VERUSF"; then
       cat "$VERUSF"
     else
       printf 'MISSING VERUS SUMMARY (infra failure)\n'
     fi
     printf '```\n'
     printf '\n'
     ```
   - In `INFRA_MISSING` assembly (immediately after the `fuzz` check), append `verus` when `! is_present "$VERUSF"`, and write `printf 'VERUSF=%s\n' "$VERUSF"` to `$OUT_ENV`.
3. In `scripts/tests/assurance-report-body-test.sh`:
   - Add `make_verus_artifact` (creates `$root/art-verus-proof/verus-summary.txt` with `status=PASS`, `verify_exit=0`, `oracle_exit=0`, `verify_results=verification results:: 12 verified, 0 errors`) and `make_verus_failed_proof_artifact` (creates `$root/art-verus-proof/verus-summary.txt` with `status=FAIL`, `verify_exit=1`, `oracle_exit=0`, `verify_results=verification results:: 11 verified, 1 errors`, and an error excerpt line).
   - Update `make_all_present` to invoke `make_verus_artifact "$root"`.
   - Update `run_body_to` to pass `VERUS_RESULT="${SCEN_VERUS_RESULT:-unknown}"`.
   - Update `prepare_publish_env` to read `VERUSF="$(env_value VERUSF)"` and update the runner loop `unset` lines (lines 1048 to 1049) to include `SCEN_VERUS_RESULT` and `VERUSF` so no scenario leaks Verus state into the next test.
   - Update existing manual-fixture scenarios (`t_baseline_missing`, `t_fuzz_missing`, `t_rotation_missing`, `t_baseline_legs_all_present`, `t_baseline_legs_one_missing`, `t_baseline_legs_partial`, `t_retry_no_config_falls_back_to_legacy`, `t_publish_zero_survivors_prev_exists`) to call `make_verus_artifact "$WORK/artifacts"`, preserving their exact `INFRA_MISSING` expectations.
   - Update `t_zero_artifacts` to assert `| verus-proof | unknown |`, `MISSING VERUS SUMMARY (infra failure)`, `INFRA_MISSING` equal to `"baseline rotating fuzz verus"`, and `VERUSF` equal to `""`.
   - Update `t_publish_zero_artifacts_prev_exists` to assert `INFRA_MISSING` equals `"baseline rotating fuzz verus"`.
   - Add and register the three new Verus test functions (`t_verus_missing`, `t_verus_proof_failure_non_infra`, `t_verus_table_row_placement`) specified under **Tests** below.
4. In `scripts/tests/assurance-workflow-shape-test.sh`:
   - Add `check_verus_proof_job` and `check_report_needs_verus` functions and register both in the `checks` array in `main()`:
     - `check_verus_proof_job`: asserts workflow `env:` defines `VERUS_VERSION:`, `VERUS_RUST_VERSION:`, `VERUS_Z3_VERSION:`, `VERUS_VSTD_VERSION:`, and `VERUS_X86_LINUX_SHA256:`; extracts `verus-proof` job and verifies `components: rustc-dev, llvm-tools`, `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`, `sha256sum -c`, `version.json`, `Cold-checkout assertion`, `art-verus-proof`, and `if-no-files-found: error`.
     - `check_report_needs_verus`: extracts `report` job and verifies `verus-proof` is listed on its `needs:` line and `VERUS_RESULT: ${{ needs.verus-proof.result }}` appears in its `env:` block.
5. Verify `AGENTS.md` was NOT modified (`git diff AGENTS.md` is empty; Verus is absent from `## QUALITY GATES` and `## COMPONENT LANES`), run both offline assurance test scripts, run a local YAML parse check and lockstep check, and run `nix develop -c bash scripts/gates-local.sh`.

**Tests:**
- `t_verus_missing` (`scripts/tests/assurance-report-body-test.sh`):
  - **setup:** Complete baseline (`make_mutants_toml` + `make_baseline_leg` for `LEG_SSRF`, `LEG_MQTT`, `LEG_JMS` with exit 0), `make_rotating_artifact`, `make_fuzz_artifact`, and `make_config_artifact`, with NO `art-verus-proof` directory.
  - **action:** Run `run_body "$WORK/artifacts"`.
  - **assert:** Exit status 0; body contains `## Verus formal verification` and `MISSING VERUS SUMMARY (infra failure)`; `INFRA_MISSING` equals `"verus"`; `VERUSF` equals `""`.
  - **command:** `bash scripts/tests/assurance-report-body-test.sh`
  - **expected:** Fails (test missing and `verus` not in `INFRA_MISSING`) before Steps 2 and 3; passes after Step 3.
- `t_verus_proof_failure_non_infra` (`scripts/tests/assurance-report-body-test.sh`):
  - **setup:** Complete baseline legs (`make_mutants_toml` + 3 passing `make_baseline_leg`s), `make_rotating_artifact`, `make_fuzz_artifact`, `make_config_artifact`, and `make_verus_failed_proof_artifact` (`status=FAIL`, `verify_exit=1`, failure excerpt), with `SCEN_VERUS_RESULT=success`.
  - **action:** Run `run_body "$WORK/artifacts"`.
  - **assert:** Exit status 0; body contains `| verus-proof | success |`, `## Verus formal verification`, `status=FAIL`, `verify_exit=1`, and zero `MISSING` lines; `INFRA_MISSING` equals `""` (anti-obstruction: proof failure is issue content, not an infra gap).
  - **command:** `bash scripts/tests/assurance-report-body-test.sh`
  - **expected:** Fails before Steps 2 and 3; passes after Step 3.
- `t_verus_table_row_placement` (`scripts/tests/assurance-report-body-test.sh`):
  - **setup:** Empty `$WORK/artifacts` directory with `SCEN_BASE_RESULT=failure`, `SCEN_RETRY_RESULT=failure`, `SCEN_ROT_RESULT=success`, `SCEN_VERUS_RESULT=success`.
  - **action:** Run `run_body "$WORK/artifacts"` and inspect line adjacency in `## Tool jobs`.
  - **assert:** `| mutants-baseline-retry | failure |` directly follows `| mutants-baseline | failure |`, and `| verus-proof | success |` directly follows `| mutants-rotating | success |`.
  - **command:** `bash scripts/tests/assurance-report-body-test.sh`
  - **expected:** Fails before Steps 2 and 3; passes after Step 3.
- `assurance_workflow_shape_verus_checks` (`scripts/tests/assurance-workflow-shape-test.sh` — `check_verus_proof_job` and `check_report_needs_verus`):
  - **setup:** Updated `.github/workflows/assurance-monthly.yml` and `scripts/tests/assurance-workflow-shape-test.sh`.
  - **action:** Run `bash scripts/tests/assurance-workflow-shape-test.sh`.
  - **assert:** Exits 0 with all 13 checks passing (11 existing checks including `check_cache_keys` plus `check_verus_proof_job` and `check_report_needs_verus`).
  - **command:** `bash scripts/tests/assurance-workflow-shape-test.sh`
  - **expected:** Fails (missing `verus-proof` job / report wiring) before Steps 1 and 4; passes after Step 4.
- `local_yaml_and_lockstep_check` (Workflow syntax and pin-sync check):
  - **setup:** Completed `flake.nix`, `verification/Cargo.toml`, `verification/Cargo.lock`, and `.github/workflows/assurance-monthly.yml`.
  - **action:** Parse `.github/workflows/assurance-monthly.yml` with a PyYAML Python environment built from the locked `nixpkgs` flake input (`python3.withPackages (ps: [ ps.pyyaml ])`), run the exact pin-lockstep check across `flake.nix`, `.github/workflows/assurance-monthly.yml`, and `verification/Cargo.toml`, and run `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml`.
  - **assert:** Workflow parses cleanly with `verus-proof` present in `jobs` and in `jobs.report.needs`; all 5 pins (`VERUS_VERSION`, `VERUS_RUST_VERSION`, `VERUS_Z3_VERSION`, `VERUS_VSTD_VERSION`, `VERUS_X86_LINUX_SHA256`) match identically across `flake.nix`, `.github/workflows/assurance-monthly.yml`, and `verification/Cargo.toml`; `cargo metadata --locked` exits 0.
  - **command:** `nix shell --impure --expr '(import (builtins.getFlake (toString ./.)).inputs.nixpkgs { system = builtins.currentSystem; }).python3.withPackages (ps: [ ps.pyyaml ])' -c python3 -c "import yaml, pathlib; doc = yaml.safe_load(pathlib.Path('.github/workflows/assurance-monthly.yml').read_text()); assert 'verus-proof' in doc['jobs']; assert 'verus-proof' in doc['jobs']['report']['needs']; print('YAML OK')" && nix develop -c python3 -c "import re, pathlib; wf=pathlib.Path('.github/workflows/assurance-monthly.yml').read_text(); fl=pathlib.Path('flake.nix').read_text(); vc=pathlib.Path('verification/Cargo.toml').read_text(); assert re.search(r'verusVersion\s*=\s*\"0\.2026\.12\.20\.7c69201\"', fl); assert re.search(r'verusRustVersion\s*=\s*\"1\.100\.1\"', fl); assert re.search(r'verusZ3Version\s*=\s*\"4\.16\.0\"', fl); assert 'eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365' in fl; assert 'VERUS_VERSION: \"0.2026.12.20.7c69201\"' in wf; assert 'VERUS_RUST_VERSION: \"1.100.1\"' in wf; assert 'VERUS_Z3_VERSION: \"4.16.0\"' in wf; assert 'VERUS_VSTD_VERSION: \"0.0.0-2026-12-20-0236\"' in wf; assert 'VERUS_X86_LINUX_SHA256: \"eadaef1792343e7bb8c220d63411d228d898085f5a66bca79e15754cf443b365\"' in wf; assert 'vstd = \"=0.0.0-2026-12-20-0236\"' in vc; print('lockstep OK')" && nix develop .#verus -c cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml > /dev/null`
  - **expected:** Fails before Step 1; exits 0 and prints `YAML OK` and `lockstep OK` after Step 1.

**Acceptance:**
- `bash scripts/tests/assurance-report-body-test.sh` exits 0 with all 24 scenarios passing (`0 failed`).
- `bash scripts/tests/assurance-workflow-shape-test.sh` exits 0 with all 13 checks passing (`0 failed`).
- `.github/workflows/assurance-monthly.yml` passes YAML parsing, lockstep verification across `flake.nix` + workflow `env:` + `verification/Cargo.toml`, and `cargo metadata --locked --format-version 1 --manifest-path verification/Cargo.toml` exits 0.
- `nix develop -c bash scripts/gates-local.sh` exits 0 (all workspace registry gates and applicable component lanes pass).
- `git diff flake.lock` and `git diff AGENTS.md` are both empty.

- [x] 1.3
