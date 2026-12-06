# Proposal: msrv-197-wasmtime50

## Why

`main` @ `db634fdb4` fails the CI `audit` gate with **14 vulnerabilities**, all
against the wasmtime 49.0.x family (the 49 line is EOL). Headline:
RUSTSEC-2026-0639 (7.5 high — Spectre guards missing in `memory.copy` /
`memory.fill`), plus memory corruption (6.1), component self-instantiation
panic (6.0), stale-exit FP guest→host segfault (6.0), canceled-subtask-id
panic (5.3), and eight lower-severity findings. The fix windows are
`>=48.0.11, <49` (MSRV 1.95, a downgrade from 49) or `>=50.0.4` / `>=51.0.1`
(both MSRV **1.97**). The workspace floor is 1.96, so the fix requires an
MSRV move.

Owner decision 2026-12-06 (bd `rc-6yspc`): option **A** — floor 1.96 → 1.97
and wasmtime **50.0.4** (not 51; Dependabot PR 83 stays open for later).
Adding `.cargo/audit.toml` ignores is out of bounds:
`camel-component-wasm` runs untrusted guests, which is exactly the threat
model of these advisories.

## What Changes

- **MSRV floor 1.96 → 1.97**: `Cargo.toml` (`rust-version`), `fuzz/Cargo.toml`
  (`rust-version`), `.github/workflows/ci.yml` `msrv-check` job (name
  `MSRV (1.96.0)` → `MSRV (1.97.0)`, `toolchain: "1.96.0"` → `"1.97.0"`;
  `cargo check --workspace --locked` stays).
- **ADR-0095**: append a dated amendment section (floor 1.96 → 1.97, the
  wasmtime-advisory trigger, the 48.0.11-downgrade rejection, published-crate
  inheritance). Original decision text untouched.
- **User docs**: README badge + "Requires Rust" line, `docs/src/getting-started/index.md`,
  and both 1.89 lines in `docs/src/getting-started/installation.md` move to
  1.97. Historical `docs/status.md` / `docs/roadmap.md` records stay.
- **wasmtime 49.0.4 → 50.0.4 (exact)**: workspace `Cargo.toml` moves
  `wasmtime` to `=50.0.4` (keeping `default-features = false` + the feature
  list, reconciling any feature renames 49 → 50 and naming them in the
  park) and `wasmtime-wasi` to `=50.0.4` (no default-features override
  today — its effective feature set is preserved); manifests first, then
  `Cargo.lock` moved, both resolutions verified, movement confined to the
  wasmtime family's own transitive closure.
- **Host wiring** in `crates/components/camel-component-wasm/src/` adapted to
  the wasmtime 50 API: `HasIo`/`HasData` split, `WasiCtxView`/ctx accessors,
  hand-registered WASI interfaces in `wasi_surface.rs`, error conversions.
  **Guest contract unchanged** — WIT world, exported functions, capability
  semantics stay; an unregistered interface must still fail the guest's
  import. The crate's Rust public surface is not version-frozen: signatures
  exposing wasmtime types move with the 50 line (documented type-version
  break); the WIT ABI and Camel-owned interfaces do not change. A new
  non-ignored link-time denial test
  (`unregistered_wasi_imports_fail_at_link`) pins the denial boundary.

**Spec impact:** none — no runtime requirement, scenario, or capability
surface changes (`skip_specs: true`). The decision record is the ADR-0095
amendment.

**Explicitly excluded:** wasmtime 51 (PR 83), any `.cargo/audit.toml` change,
guest WIT / `.wasm` hand edits, dependency bumps beyond
`wasmtime`/`wasmtime-wasi` and their own transitive closure (any transitive
move is reported).

## Acceptance criteria

- `cargo audit --json` exits 0 with `vulnerabilities.count == 0`, **no**
  wasmtime-family advisories anywhere in the output (warnings included), and
  the `.cargo/audit.toml` diff against the merge base is empty; the nine
  pre-existing non-wasmtime unmaintained warnings stay allow-listed and are
  NOT a failure — they are recorded verbatim in the park, out of gate. The
  JSON evidence is shown (the installed cargo-audit omits a human-readable
  "0 vulnerabilities" line on success — JSON is the evidence of record).
- `cargo test -p camel-component-wasm` green, including the gate suites
  `integration`, `hardening`, `security_policy`, `bean_streaming_integration`,
  `return_stream_integration`, `producer_emission_test` (feature-gating
  stated). The `#[ignore]`-gated per-target suites mirroring ci.yml's
  `wasm-integration` job run locally after rebuilding guest fixtures
  (`cargo build --target wasm32-wasip2`), or are declared CI-deferred with
  the target check shown.
- `cargo check --workspace --locked` green. On 1.97.0 exactly: CI-deferred
  (no 1.97.0 toolchain installed locally); the **evidence** for the floor
  move is the manifests (`rust-version = 1.97`) plus the maximum declared
  `rust-version` across the **whole locked graph** `msrv-check` builds —
  direct, transitive, and build dependencies — all ≤ 1.97.0. Exact-floor
  **proof** is CI's renamed `msrv-check` job and gates the merge.
- `cargo fmt --check --all`, `cargo build --workspace`, the AGENTS.md clippy
  registry, `cargo test --workspace --lib`,
  `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
  `bash scripts/gates-local.sh`, `openspec validate
  msrv-197-wasmtime50 --type change --json` all green.

## Risk budget

- The API adaptation is confined to host-side wiring; capability semantics
  must not change. If the migration forces a guest-contract change or drops a
  gate test, the mission parks `blocked: guest-contract` with evidence.
- MSRV-1.97.0-exact proof is CI's (`msrv-check` job); local proof uses the
  default 1.99.1 toolchain plus manifest evidence.
- Lockfile movement is limited to the wasmtime family and its own transitive
  closure; any wider movement is surfaced in the park instead of silently
  accepted.

## Affected crates

- workspace root: `Cargo.toml`, `fuzz/Cargo.toml`, `.github/workflows/ci.yml`
- `camel-component-wasm`: host wiring, one added link-denial test; WIT ABI
  and Camel-owned interfaces frozen, Rust signatures exposing wasmtime
  types move with the 50 line (documented break)
- docs: `README.md`, `docs/adr/0095-msrv-policy.md`,
  `docs/src/getting-started/{index,installation}.md`

**bd:** `rc-6yspc` (p3, in_progress).
