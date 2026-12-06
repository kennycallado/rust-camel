# Design: msrv-197-wasmtime50

## Approach

Two coordinated moves, one slice: raise the toolchain floor to 1.97 and move
the WASM runtime off the EOL 49 line, so `cargo audit` goes green without a
single advisory ignore.

1. **Floor move (manifest + CI + docs).** `rust-version = "1.97"` in the
   workspace `Cargo.toml` and `fuzz/Cargo.toml`; ci.yml `msrv-check` renamed
   to `MSRV (1.97.0)` with `toolchain: "1.97.0"` (the `cargo check
   --workspace --locked` invocation stays). ADR-0095 gets a dated amendment
   **appended** (original decision untouched). User-facing docs that still
   claim 1.89 (README badge + Requires-Rust line, getting-started index,
   both installation.md lines) move to 1.97; historical
   `docs/status.md`/`docs/roadmap.md` entries stay as records.
2. **wasmtime 49.0.4 → 50.0.4 (exact).** Workspace `Cargo.toml` moves both
   deps to **`=50.0.4`** (`wasmtime = { version = "=50.0.4", … }`,
   `wasmtime-wasi = "=50.0.4"`), manifests edited first, then both lockfile
   resolutions verified. `wasmtime` keeps `default-features = false` and the
   current feature list; any feature the 50 line renamed/removed is replaced
   with its documented successor and the rename is named in the park.
   `wasmtime-wasi` carries no `default-features` override today
   (`Cargo.toml:313`) — its **effective feature set** (whatever defaults +
   unification resolve today) is preserved, not re-designed. The lock move
   is limited to the wasmtime family and its own transitive closure; any
   movement beyond it parks the change with evidence.
3. **Host wiring adaptation.** `crates/components/camel-component-wasm/src/`
   is the only source area. Known 49 → 50 traps (mission 529): the
   `HasIo`/`HasData` trait split for `WasmHostState`, `WasiCtxView`/ctx
   accessors, the hand-registered WASI interfaces in `wasi_surface.rs`, and
   the `Error → wasmtime::Error` conversions the compiler demands.
   Capability denials stay byte-identical in behavior: an unregistered
   interface must still fail the guest's import; the hardened context gains
   no permissions. **Guest contract frozen**: WIT world, exported functions,
   capability semantics unchanged; `.wasm` fixtures are never hand-edited —
   if a rebuild is genuinely forced, rebuild via
   `cargo build --target wasm32-wasip2` and say so.
   **Link-time denial test (new, non-ignored):**
   `unregistered_wasi_imports_fail_at_link` in the `wasi_surface.rs` test
   module — arrange a production `Engine` + `Linker<WasmHostState>` wired
   exactly as production does: `register_command_adapter_wasi` only (it
   internally registers the minimal clocks+random surface; nothing else);
   act by compiling inline component-WAT modules importing the
   **resource-owning interfaces** `wasi:filesystem/types` (owns the
   `descriptor` resource) and `wasi:sockets/network` (owns the `network`
   resource) — NOT the downstream aliased users (`preopens` imports
   `descriptor` from `types`; `instance-network` imports `network` from
   `sockets/network`; the generated registration helpers do not register
   aliased resources, so a control built on them cannot resolve the probes
   and the production linker rejects the owner import first) —
   **version-qualified with the exact `@0.2.x` version the registered
   wasmtime-wasi 50.0.4 interfaces carry** (`@0.2.12` for both probe
   interfaces; unversioned probes are invalid: wasmtime requires `@version`
   for semver fallback, so an unversioned probe fails vacuously even if the
   interface were registered), each probe EXPORTING a fresh instance of the
   resource its imported interface OWNS (`descriptor` for
   `wasi:filesystem/types`, `network` for `wasi:sockets/network`) — a fresh
   resource export is nonempty (wasmtime rejects the component when the
   exported resource's definition is missing), so non-vacuousness holds
   without any function export (`wasi:sockets/network`'s only function is
   `@unstable` and takes a resource owned by `wasi:io/error`, so a
   single-import probe cannot depend on function exports); assert
   `Linker::instantiate_pre(&component)`
   reports the **named versioned import** as unresolved on the production
   linker, before any guest code runs.
   **Non-vacuousness is proven with a control:** the SAME probe components
   must be instantiated against a control linker that additionally registers
   those two resource-owning interfaces on the CONTROL LINKER ONLY, with
   DEFAULT link options for `network` (test-only scaffolding — production
   registration is untouched), and `instantiate_pre` must return **Ok**
   there — proving the denial comes from non-registration, not from a
   malformed probe. No guest fixture, no
   `.wasm` artifact, no allowlist change — host-only, runs in
   `cargo test -p camel-component-wasm`. Additionally the `--ignored`
   per-target suites that ci.yml's `wasm-integration` job runs
   (ci.yml:653-656, `allowlist-ignore.txt`-driven) are run **locally** after
   rebuilding the guest fixtures with `cargo build --target
   wasm32-wasip2`; if the wasm32-wasip2 target is unavailable locally, the
   run is declared CI-deferred in the park with the target check shown.
4. **MSRV evidence (not proof).** No 1.97.0 toolchain is installed locally
   (nix rustc 1.99.1 default; no rustup), so the exact-floor build is
   **CI-deferred** to the renamed `msrv-check` job, which remains the merge
   gate for the 1.97.0 claim. Local evidence: default-toolchain
   `cargo check --workspace --locked` green; manifest `rust-version = 1.97`;
   and, across the **locked graph** `msrv-check` will build (direct AND
   transitive AND build dependencies, from `cargo metadata --locked`), the
   maximum declared `rust-version` of every package that publishes one must
   be ≤ 1.97.0 — shown as a computed table/summary in the park, framed as
   evidence, never as proof.

**Probes already run (design-time):** crates.io index reachable;
`wasmtime 50.0.4` exists; `cargo update -p wasmtime --precise 50.0.4
--dry-run` fails only because the manifest still requires `^49.0.4`
(required via `workspace = true` from `camel-component-wasm`) — so the
order is manifest-first, then lock.

## Affected crates

- workspace root: `Cargo.toml` (rust-version, wasmtime, wasmtime-wasi),
  `fuzz/Cargo.toml` (rust-version)
- `camel-component-wasm`: host wiring + one added link-denial test. The
  **WIT ABI, capability semantics, and all Camel-owned interfaces are
  frozen**, but the crate's Rust public surface is NOT version-frozen:
  signatures like `WasmHostState.wasi: WasiCtx` (`runtime.rs`) and
  `peel_concurrent(.., wasmtime::Error)` (`error.rs`) expose wasmtime types
  and move with the 50 line — a host-side type-version break for any caller
  that consumes wasmtime types directly through this crate; documented in
  the park.
- `.github/workflows/ci.yml`: msrv-check job
- docs: `README.md`, `docs/adr/0095-msrv-policy.md` (append-only),
  `docs/src/getting-started/index.md`,
  `docs/src/getting-started/installation.md`
- `Cargo.lock`: wasmtime family + own transitive closure

## Architecture boundaries

- Data/control plane split untouched: no runtime, DSL, or pipeline behavior
  changes; the change is a component-layer runtime-version move plus repo
  metadata.
- `camel-component-wasm` remains the only wasmtime consumer; host wiring
  stays inside the component crate (hexagonal boundary — the component's
  port surface to `camel-component-api` does not change).
- No capability additions to the guest surface; hardening suite
  (`security_policy`, `hardening`) must stay green as-is — a softened
  denial is a spec-level defect, not a fix.

## Alternatives considered

- **wasmtime 48.0.11 (sub-1.97 fix window)** — rejected: it is a *downgrade*
  from 49 and re-opens the 49-line advisories' cousins; owner picked 50.
- **wasmtime 51.0.1** — rejected for this slice: PR 83 owns the 51 bump;
  keeping 50.0.4 keeps this change mechanical.
- **`.cargo/audit.toml` ignores** — rejected outright: the component runs
  untrusted guests; ignoring exactly these advisories is the wrong risk
  trade. Mission forbids touching `.cargo/audit.toml`.
- **Defer the bump, stay on 49** — rejected: CI `audit` gate is red on main
  today; the 49 line is EOL and gets no further fixes.
