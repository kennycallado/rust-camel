# Tasks: msrv-197-wasmtime50

## Manifest & CI floor

### Task 1.1: MSRV floor 1.96 → 1.97 (workspace, fuzz, CI)

**Files:**
- `Cargo.toml` (modified — line 65)
- `fuzz/Cargo.toml` (modified — line 5)
- `.github/workflows/ci.yml` (modified — msrv-check job, lines 84 and 100)

**Steps:**
1. In `Cargo.toml` change `rust-version = "1.96"` to `rust-version = "1.97"` (no other line in the file changes).
2. In `fuzz/Cargo.toml` change `rust-version = "1.96"` to `rust-version = "1.97"`.
3. In `.github/workflows/ci.yml` change `name: MSRV (1.96.0)` to `name: MSRV (1.97.0)` and `toolchain: "1.96.0"` to `toolchain: "1.97.0"`. Do not touch any other line of the job (`cargo check --workspace --locked` stays).

**Tests:** (verification commands, no new Rust tests in this task)
- `rust-version-floor-set`: `grep -n 'rust-version = "1.97"' Cargo.toml fuzz/Cargo.toml` → exactly one match per file (exit 0); `! grep -q 'rust-version = "1.96"' Cargo.toml fuzz/Cargo.toml` → exit 0 (no stale floor remains).
- `ci-msrv-job-renamed`: `grep -n 'MSRV (1.97.0)' .github/workflows/ci.yml && grep -n 'toolchain: "1.97.0"' .github/workflows/ci.yml` → both match; `! grep -q '1\.96' .github/workflows/ci.yml` → exit 0.
- `ci-yaml-parses`: `python3 -c "import yaml; yaml.safe_load(open('.github/workflows/ci.yml'))"` → exits 0.

**Acceptance:**
- All three verification commands exit 0.
- `git diff --stat` for this task shows exactly the three files above; no hunk touches any other line of the msrv-check job.

- [x] 1.1

## Docs & decision record

### Task 1.2: User docs 1.89 → 1.97 + ADR-0095 dated amendment

**Files:**
- `README.md` (modified — line 5 badge, line 18 Requires-Rust line)
- `docs/src/getting-started/index.md` (modified — line 8)
- `docs/src/getting-started/installation.md` (modified — lines 9 and 133)
- `docs/adr/0095-msrv-policy.md` (modified — append-only amendment section)

**Steps:**
1. `README.md` line 5: badge `rust-1.89%2B` → `rust-1.97%2B`; line 18: `Requires **Rust 1.89** or newer (stable).` → `Requires **Rust 1.97** or newer (stable).`
2. `docs/src/getting-started/index.md` line 8: `(1.89 or newer)` → `(1.97 or newer)`.
3. `docs/src/getting-started/installation.md` line 9: `requires Rust 1.89 or newer` → `requires Rust 1.97 or newer`; line 133: `rust-camel needs 1.89 or newer.` → `rust-camel needs 1.97 or newer.`
4. Append to `docs/adr/0095-msrv-policy.md` (do NOT edit any existing line) a new section `## Amendment 2026-12-06: floor 1.96 → 1.97 (wasmtime 50)` stating: (a) the floor moves 1.96 → 1.97; (b) the trigger is the wasmtime 49 line going EOL with 14 open advisories whose only fix windows are `>=48.0.11, <49` (a downgrade from 49 — rejected) or `>=50.0.4` / `>=51.0.1` (both MSRV 1.97; 50.0.4 chosen now, 51 owned by Dependabot PR 83); (c) every published crate inherits the floor via the workspace `rust-version`; (d) the `msrv-check` CI job pins `1.97.0` exactly per this ADR's exact-floor rule.

**Tests:** (verification commands, no new Rust tests in this task)
- `no-stale-msrv-claims`: `! grep -q '1\.89' README.md docs/src/getting-started/index.md docs/src/getting-started/installation.md` → exit 0.
- `historical-records-untouched`: `git diff --name-only -- docs/` lists only `docs/src/getting-started/index.md`, `docs/src/getting-started/installation.md`, `docs/adr/0095-msrv-policy.md`. (Note: the mission order mentions historical `docs/status.md` / `docs/roadmap.md` records — neither file exists in the repo; the guard above verifies the docs/ diff contains exactly the three task files, and the phantom reference is reported in the park.)
- `adr-amendment-present`: `grep -n '^## Amendment 2026-12-06' docs/adr/0095-msrv-policy.md` → 1 match, and `git diff docs/adr/0095-msrv-policy.md` shows only additions (no deleted lines).

**Acceptance:**
- All three verification commands exit 0 with the stated counts.
- `docs/adr/0095-msrv-policy.md` diff is pure addition (append-only).

- [x] 1.2

## Dependency move

### Task 1.3: wasmtime + wasmtime-wasi → =50.0.4 exact (manifest-first, then lock)

**Files:**
- `Cargo.toml` (modified — lines 312-313 only)
- `Cargo.lock` (modified — wasmtime family + own transitive closure only)

**Steps:**
1. **Baseline FIRST — before editing any pin.** Parse `Cargo.lock` into a table of `(name, version, source)` triples (not name→version: parallel versions of one crate must not be lost). Record the pre-change reachability set BY `(name, version)` IDENTITY (not name-only — a name-only union can admit an unrelated parallel version): `cargo tree -e normal,build --target all -p wasmtime -p wasmtime-wasi --locked -f '{p}'` (`--locked` is mandatory — an unlocked `cargo tree` re-resolves and REWRITES `Cargo.lock` even when it later fails). Record pre-change ROOT-ONLY activated features — the `{f}` format prints the whole tree's features and its sorted/deduped output drifts across the update even when the root set is identical, so keep only the root line: `cargo tree -f '{l} [{f}]' --locked -p wasmtime | head -1` and the same for `wasmtime-wasi`.
2. In `Cargo.toml` line 312 change `version = "49.0.4"` to `version = "=50.0.4"` keeping `default-features = false` and the existing feature list byte-identical. If `cargo metadata` then reports an unknown/renamed feature, replace ONLY that feature with wasmtime 50's documented successor, and record the old→new name in the task report (do not drop a feature silently).
3. Line 313: `wasmtime-wasi = "49.0.4"` → `wasmtime-wasi = "=50.0.4"` (no `default-features` override added — preserve today's effective feature set).
4. Move the lock: with `CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target` set, run `cargo update -p wasmtime -p wasmtime-wasi` (workspace `Cargo.toml` is the single source; `camel-component-wasm` inherits via `workspace = true` — no crate-local pins).
5. Verify the closure. Recompute the post-change snapshots exactly as in step 1 (same `--locked` commands, `(name, version)` reachability identity, root-only feature line). The permitted-mover set is the **union** of pre- and post-change reachability sets (compared as `(name, version)` pairs) — this catches removals and target-specific edges a post-only tree misses. Diff the two `(name, version, source)` tables: every triple whose version changed must be in the union (wasmtime's lockstep crates like `wiggle`, `wasmparser`, `wat`, `cranelift-*`, `regalloc2`, `wasi` are expected; note `wasmtimer` is an UNRELATED crate that merely shares the prefix — it must not move). If any changed triple is outside the union, STOP and report `closure-violation: <pkg> <old>→<new>`. Then diff each ROOT package's **normalized feature set** (take the root line from each snapshot, split the feature list, sort + dedupe) between pre and post: each delta must be a documented 49→50 feature rename (record old→new) or STOP with `feature-delta-unexplained: <feature>`.
6. Verify single-version resolution: `grep -A1 '^name = "wasmtime"$' Cargo.lock` → `version = "50.0.4"`, same for `wasmtime-wasi`; then `cargo tree -i wasmtime --target all` and `cargo tree -i wasmtime-wasi --target all` each show exactly one 50.0.x root (command may fail on `cargo tree -i` for workspace-unification reasons — if so use `cargo tree -i wasmtime` without `--target all` and say so).
7. Early audit signal (informational, not gating): run `cargo audit --json` and record `vulnerabilities.count` and the count of advisories whose package starts with `wasmtime` (expect 0 wasmtime-family entries after this task). Any non-wasmtime advisories are recorded verbatim, not fixed in this change.

**Tests:** (verification commands, no new Rust tests in this task)
- `lock-shows-50.0.4`: `grep -A1 '^name = "wasmtime"$' Cargo.lock` → `version = "50.0.4"`; same for `wasmtime-wasi`.
- `closure-contained`: from the step-1 vs step-5 `(name, version, source)` tables, every triple whose version changed must appear in the union of pre/post `(name, version)`-identity reachability sets (lockstep crates `wiggle`/`wasmparser`/`wat`/`cranelift-*`/`regalloc2`/`wasi` expected; `wasmtimer` must NOT appear); any mover outside the union is reported and stopped per step 5.
- `feature-list-reconciled`: `CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target cargo metadata --format-version 1 >/dev/null` exits 0 (full resolution — this validates wasmtime 50 feature names; step 4's `cargo update` resolution error naming an unknown feature is the authoritative rename detector), AND the step-5 normalized root feature-set diff shows only documented renames.

**Acceptance:**
- `Cargo.lock` resolves with wasmtime family at 50.0.4 and zero packages moved outside the union of pre/post wasmtime-closure reachability; every wasmtime/wasmtime-wasi feature delta is a recorded rename.
- The task report states: the moved-package list (old→new), any feature rename applied (old→new), and the `cargo tree -i` single-version proof lines.
- The workspace is NOT expected to compile `camel-component-wasm` at this task boundary — that is Task 1.4's deliverable.

- [x] 1.3

## Host wiring & verification

### Task 1.4: Adapt camel-component-wasm to wasmtime 50 + link-time denial test

**Files:**
- `crates/components/camel-component-wasm/src/runtime.rs` (modified — WasmHostState trait impls, ctx accessors)
- `crates/components/camel-component-wasm/src/wasi_surface.rs` (modified — interface registration API + new test)
- `crates/components/camel-component-wasm/src/error.rs` (modified — error conversions the compiler demands)
- `crates/components/camel-component-wasm/src/host_functions.rs`, `bindings.rs`, `wasm_plugin_context.rs`, `stream_bridge.rs`, `source_host.rs` (modified — only where the compiler demands)
- `crates/components/camel-component-wasm/tests/**` (modified — only where the 50 API forces it; no test deletion, no new `#[ignore]`)

**Steps:**
1. Set `CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target` and run `cargo check -p camel-component-wasm --all-targets 2>&1 | head -120`; enumerate the compiler's API-demands (expected: `HasIo`/`HasData` split for `WasmHostState`, `WasiCtxView`/ctx accessor renames, `wasi_surface.rs` `add_to_linker` signature changes, `wasmtime::Error` conversion changes).
2. Adapt host wiring file-by-file following the compiler, preserving semantics: capability denials identical (an unregistered interface still fails the guest's import; the hardened `WasiCtx` gains no preopens/network/stderr); `register_minimal_wasi` and `register_command_adapter_wasi` keep registering exactly clocks+random and the command-adapter surface — no new interfaces.
3. Discover the exact versioned interface names AND the RESOURCE each owning interface OWNS, as wasmtime-wasi 50.0.4 declares them: `grep -rhoE 'wasi:(filesystem|sockets)/[a-z-]+@[0-9.]+' ~/.cargo/registry/src/*/wasmtime-wasi-50.0.4/ | sort -u` (the versioned strings live in the crate's `wit/` files, not `src/` — grep the whole crate dir), then read the crate's `wit` sources for `wasi:filesystem/types@0.2.12` (OWNS the `descriptor` resource) and `wasi:sockets/network@0.2.12` (OWNS the `network` resource) and record each owning interface's owned resource — do NOT probe the downstream aliased users (`preopens` imports `descriptor` from `types`; `instance-network` imports `network` from `sockets/network`; the generated registration helpers do not register aliased resources, so a control built on them cannot resolve). If the registry path differs, locate it via `find "${CARGO_HOME:-$HOME/.cargo}" -maxdepth 8 -type d -name 'wasmtime-wasi-50.0.4' 2>/dev/null | head -1` and grep there; record the found versioned names in the report. Function exports are NOT required by the probes: `wasi:sockets/network`'s only function `network-error-code` is `@unstable` and takes a resource owned by `wasi:io/error`, so a single-import probe cannot depend on it — the probe shape is the OWNED-RESOURCE export (step 4), not a function signature.
4. Add test `unregistered_wasi_imports_fail_at_link` to the `#[cfg(test)] mod tests` in `wasi_surface.rs`. Build two probe components (inline component-WAT), each importing ONE resource-owning interface and exporting a FRESH INSTANCE of the resource that interface OWNS (from step 3): `wasi:filesystem/types@0.2.12` exporting a fresh `descriptor`, and `wasi:sockets/network@0.2.12` exporting a fresh `network`. A fresh resource export is nonempty — wasmtime rejects the component when the exported resource's definition is missing — so non-vacuousness holds without any function export; versions are the exact ones discovered in step 3, expected `@0.2.12` (unversioned probes are invalid and must not be used). Arrange two linkers over a production `wasmtime::Engine`: the PRODUCTION linker (`wasmtime::component::Linker<crate::runtime::WasmHostState>` with `register_command_adapter_wasi` applied only — it internally registers the minimal clocks+random surface; nothing else is registered) and a CONTROL linker (production wiring PLUS explicit registration of the two probed resource-owning interfaces on the CONTROL LINKER ONLY — registered the same way `wasi_surface.rs` registers clocks, from the same wasmtime_wasi module the versioned names came from, with DEFAULT link options for `network`; CONTROL IS TEST-ONLY SCAFFOLDING — production registration and the hardened context stay byte-identical, no new permissions anywhere). Act: `linker.instantiate_pre(&component)` (wasmtime 50.0.4 takes only `&Component`, no store argument) — each probe against BOTH linkers. Assert: against the PRODUCTION linker, each probe returns the unresolved-import error naming the exact versioned interface (exact name match, not merely containment), before any guest code runs; against the CONTROL linker, each probe's `instantiate_pre` returns **Ok** (the import fully resolves) — proving the denial comes from non-registration, not from a malformed probe.
5. If guest fixture rebuild is forced (compile error in fixture crates only), rebuild with `cargo build --target wasm32-wasip2` inside each fixture crate dir and record it; never hand-edit `.wasm`.
6. Run the crate suite (commands in Tests), then the `--ignored` per-target suites mirroring ci.yml's `wasm-integration` job after rebuilding guests. Deferral proof standard: `integration-ci-deferred` may be recorded ONLY with proof the wasm32-wasip2 stdlib is not installed in this toolchain — a `cargo build --target wasm32-wasip2` in a fixture failing with a missing-std/uninstalled-target error (exact output recorded). A guest build failing with REAL compile errors is NOT a deferral — the target works and the failure must be fixed or escalated (never `#[ignore]`, never fixture deletion).

**Tests:** (executable spec)
- `unregistered_wasi_imports_fail_at_link`: setup — two linkers over a production engine: the production linker wired exactly as runtime wiring (`register_command_adapter_wasi` only, which subsumes the minimal clocks+random registration) and a control linker that additionally registers the two resource-owning probed interfaces (`wasi:filesystem/types`, `wasi:sockets/network`; control is test-only scaffolding, DEFAULT link options for `network`, production registration untouched); probes import those interfaces version-qualified (`@0.2.12` per step 3) and export a fresh instance of the resource each interface owns (`descriptor`, `network` — a fresh resource export is nonempty: wasmtime rejects it when the resource definition is missing, so the probes are non-vacuous without any function export); action — `linker.instantiate_pre(&component)` for each probe against both linkers; assert — production linker: unresolved-import error naming the exact versioned interface, before any guest code runs; control linker: `instantiate_pre` returns `Ok` for each probe (import fully resolves). command — `CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target cargo test -p camel-component-wasm --lib unregistered_wasi_imports_fail_at_link`. expected — before the change the filter matches 0 tests (exit 0, "0 matched"); after, exactly 1 test passes.
- Full crate suite: `CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target cargo test -p camel-component-wasm` green — includes `integration` plus `hardening`, `security_policy`, `bean_streaming_integration`, `return_stream_integration`, `producer_emission_test` (all six mission-named suites; state which are `#[ignore]`-gated or feature-gated and how you ran them: feature-gated suites run with their `--features` flag; ignored ones via the per-target `-- --ignored` loop per step 6).
- Ignored per-target suites (mirror of ci.yml:653-656): rebuild guests then for each `scripts/xtask/allowlist-ignore.txt` entry run `cargo test -p camel-component-wasm --test <target> -- --ignored` — or record `integration-ci-deferred` with the step-6 deferral proof (missing wasm32-wasip2 stdlib only; guest compile failures are not deferrals).

**Acceptance:**
- `cargo check -p camel-component-wasm --all-targets` exits 0.
- `unregistered_wasi_imports_fail_at_link` passes; the full crate suite passes; the ignored per-target suites pass locally or are CI-deferred with proof.
- `cargo fmt --check -p camel-component-wasm` and `cargo clippy -p camel-component-wasm --all-targets -- -D warnings` exit 0.
- No `.wasm` hand-edit (`git status` shows no modified `tests/fixtures/*.wasm` unless rebuilt via step 5 and recorded); no test deleted; no new `#[ignore]` added; no new interface registered in `wasi_surface.rs`.
- The task report lists the 49→50 API mapping per site (file:line before→after).

- [x] 1.4

## Workspace gates & evidence pack

### Task 1.5: Workspace-level gates + MSRV/audit evidence for the park

**Files:**
- none (verification-only task; all output recorded in the task report)

**Steps:**
1. With `CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target` exported, run `set -o pipefail; cargo check --workspace --locked 2>&1 | tail -5` → cargo exit 0 (pipefail makes the pipeline status cargo's).
2. `set -o pipefail; cargo build --workspace 2>&1 | tail -3` → cargo exit 0.
3. `set -o pipefail; cargo test --workspace --lib 2>&1 | tail -15` → cargo exit 0 (this is the local substitute for CI's Docker suite; integration tests with infra are CI-owned and intentionally not run here).
4. `set -o pipefail; cargo test -p camel-core --test hexagonal_architecture_boundaries_test 2>&1 | tail -3` → cargo exit 0.
5. Audit evidence of record: `cargo audit --json` must **exit 0**; record `vulnerabilities.count` (must be 0) AND inspect the JSON `warnings` section too — it is an OBJECT keyed by warning kind (not an array): enumerate every key/group and require no advisory targeting a `wasmtime*` package in ANY group. The nine PRE-EXISTING non-wasmtime unmaintained warnings stay allow-listed in `.cargo/audit.toml` and are NOT a failure — record them verbatim in the park, out of gate. Then prove the file untouched against the change base, not just the index: `git diff $(git merge-base HEAD main)..HEAD -- .cargo/audit.toml` → empty AND `git diff HEAD -- .cargo/audit.toml` → empty.
6. MSRV evidence table: run `cargo metadata --locked --format-version 1` and compute the maximum `rust_version` across ALL packages in the resolved graph that publish one (python one-liner over the JSON is acceptable); assert the maximum is ≤ 1.97.0; save the top-5 highest `rust-version` packages as the evidence table for the park. Framed as evidence only — exact-floor proof is CI's `msrv-check` on 1.97.0.
7. `bash scripts/gates-local.sh` under a transient unit run in THIS worktree: `systemd-run --user --unit=gates-msrv-197-wasmtime50 --wait --pipe --working-directory=/home/shared/rust-camel-worktrees/msrv-197-wasmtime50 --setenv=CARGO_TARGET_DIR=/home/shared/tmp/msrv-197-wasmtime50/target --setenv=PATH="$PATH" bash scripts/gates-local.sh > /home/shared/tmp/msrv-197-wasmtime50/gates-local.log 2>&1; echo "gates-exit=$?"` — `--wait --pipe` blocks until the unit finishes and yields its exit status directly (no `--collect` GC race); a quick `systemd-run --user --wait --pipe --working-directory=$PWD pwd` probe may verify the working-directory flag first. Default skip set applies (network/docs-toolchain gates left to CI); record exit code + per-gate table from the log.
8. `openspec validate msrv-197-wasmtime50 --type change --json` → valid: true.
9. Record the host Rust type-version break explicitly in the task report: signatures exposing wasmtime types (`WasmHostState.wasi: WasiCtx`, `peel_concurrent`'s `wasmtime::Error`, and any other the migration touches) move with the 50 line — callers consuming wasmtime types directly through this crate must follow (design.md §Affected crates); WIT ABI and Camel-owned interfaces unchanged.

**Tests:** (verification commands)
- `workspace-check-locked-green`: step 1 exit 0.
- `workspace-lib-green`: step 3 exit 0.
- `hex-boundary-green`: step 4 exit 0.
- `audit-zero-wasmtime`: step 5 audit exit 0, JSON `vulnerabilities.count == 0`, no `wasmtime`-package advisory in vulnerabilities OR in any `warnings` group (warnings is an object keyed by kind — check every group), both `.cargo/audit.toml` diffs empty; the nine pre-existing non-wasmtime unmaintained warnings are allow-listed and NOT a failure.
- `msrv-evidence-max-197`: step 6 computed max ≤ 1.97.0 with the table recorded.
- `gates-local-exit-0`: step 7 exit 0 (any pre-existing failure must be proven on main and filed as bd follow-up, never silently skipped).
- `openspec-validate-clean`: step 8 valid true.

**Acceptance:**
- Every verification command exits 0 or carries the pre-authorized CI-deferred/exemption note with proof.
- The task report contains: audit JSON summary, MSRV evidence table, gates-local per-gate table with exit code, and the `.cargo/audit.toml` untouched assertion — the raw material for the mission park.

- [x] 1.5
