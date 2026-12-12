# Design: wasmtime-family-51

## Probe conclusions (2026-12-12, verified by this mission)

Probe method: scratch manifest at `/home/shared/tmp/wasmtime-family-51/probe/` with the exact 25-feature selection copied from `Cargo.toml:314`, `=51.0.1` pins on `wasmtime` and `wasmtime-wasi`, resolved with `cargo tree`. Cross-checked against crates.io metadata for 50.0.4 and 51.0.1 and against the live workspace lock.

- **Newest 51.x: 51.0.1** (wasmtime and wasmtime-wasi both published, not yanked; 51.0.0 also exists).
- **MSRV: 1.97.0** for both 50.0.4 and 51.0.1 — unchanged; toolchain rustc 1.99.1 satisfies it.
- **Feature resolution: the full 25-feature list resolves unchanged.** No selected feature was renamed or removed. Notably `wat` is *not a named feature* in either version: it is the implicit feature of the optional `wat` dependency (crates.io feature maps omit implicit features for both 50.0.4 and 51.0.1, which is why map-diffing alone is misleading). The probe resolves `features = ["wat"]` successfully on 51.0.1. No `blocked: feature-removed` condition.
- **Package inventory (expected lock delta):**
  - Family → 51.0.1 (**19**): `wasmtime`, `wasmtime-wasi`, `wasmtime-environ`, `wasmtime-internal-{component-macro, component-util, core, cranelift, fiber, jit-debug, jit-icache-coherence, unwinder, versioned-export-macros, wit-bindgen}`, `wasmtime-wasi-io`, `pulley-interpreter`, `pulley-macros`, `wiggle`, `wiggle-generate`, `wiggle-macro`.
  - Forced transitive → 0.138.1 (**13**): all `cranelift-*` in the lock (0.137.4 today).
  - Forced transitive 0.261.0 → 0.263.0 (**7**): `wasm-compose`, `wasm-metadata`, `wasmprinter`, `wit-component`, `wit-parser`, and the 0.261.0 lock entries of `wasmparser` and `wasm-encoder`. The lock carries two version lines for `wasmparser`/`wasm-encoder` (0.261.0 + 0.264.0 today): the 0.261.0 entries move to 0.263.0, the 0.264.0 entries are retained (the 51 family pins ^0.263 while other consumers hold ^0.264).
  - Unmoved: `wat` 1.264.0, `wasm-bindgen` 0.2.130, the retained 0.264.0 entries of `wasmparser`/`wasm-encoder`, and `wasmtimer` 0.4.3 — `cargo tree -i wasmtimer --target all` shows its puller is `surrealdb` (wasm-target closure), not the wasmtime family. Reconciliation note: the round-1 spec review's seven-bump figure is correct; the mission's initial five-package diff was a probe-parsing bug (dict-based inventory overwrote duplicate lock entries for the same crate name). Duplicate-aware verification (grep of both locks) confirms seven.
  - No package leaves the lock because of this move. Minimal-probe absences (`wasm-bindgen-futures`, `wit-bindgen`, `wasm-streams`, surrealdb-tree crates) are probe artifacts, not lock deltas.

## Spec scope

`skip_specs: true`. Checked `openspec/specs/`: `wasm-sandbox-hardening` and `component-error-semantics` reference wasmtime *API symbols* (e.g. `wasmtime_wasi::p2::add_to_linker_async` as a negative invariant) and trap classes — **neither pins a version**. A dependency bump introduces no new normative requirements; the normative outcome lives in the gate table. `wasmtime-wasi` 51 still ships `p2` (features `p0`–`p3`), so the sandbox-hardening invariants remain descriptive of the same API surface.

## Implementation

1. Edit `Cargo.toml:314-315`: `=50.0.4` → `=51.0.1` (both lines; no feature-list edits).
2. `cargo update -p wasmtime -p wasmtime-wasi` from the worktree root (the `=` reqs drive the precision). Expect exactly the inventory above; any other package moving without cause is a defect — re-lock and investigate, no unrelated bumps.
3. API check: `cargo build -p camel-component-wasm` then its test suite. If 51 broke APIs, count call sites first; cap is a handful — more → park with inventory (order deliverable 3). Candidate surfaces: `wasmtime::Engine/Module/Store`, `StoreLimits`, `wasmtime_wasi::{WasiCtxBuilder, p2}`; no `add_to_linker_async` in our code (spec-negative invariant).
4. WASM lanes (local): `cargo test -p camel-component-wasm` (own tests/ + src cfg(test) — `--lib` never compiles them) and `cargo test -p camel-integration-test --features wasm` (this is the lane `.github/workflows/integration-wasm.yml` runs in CI). The wasm32-wasip2 guest lanes (`-- --ignored`, prebuilt guests) are CI-owned in `.github/workflows/ci.yml` per the AGENTS.md justified exclusions; record "integration-verification-deferred-to-CI" for those.
5. Closure oracle: read the regen command from `crates/camel-cli/tests/feature_profiles.rs` header, regenerate the golden fixture, run the test. Expected canonical delta: `wasmprinter feature "features"` edge added by the 51 family. `wasmtimer` is not in the default CLI closure (host graph), so its lock status cannot move the fixture. Any other package/feature delta in the regenerated fixture is investigated before acceptance, never rubber-stamped.
6. Invariants (ADR-0106 — native aws-lc-rs, wasm targets carry no TLS provider, no manifest enables a ring provider feature):
   - `cargo tree --workspace -e features | grep -c 'rustls feature "ring"'` → prints 0.
   - Cross-check on an expanded graph so the check is not vacuous: `cargo tree --workspace --all-features -e features | grep -c 'rustls feature "ring"'` → 0, with `grep -c 'rustls feature'` > 0 on the same tree proving the edges exist (a 0 count on a graph without rustls edges is vacuous and must be reported as such).
   - `cargo tree -p camel-api --target wasm32-unknown-unknown -e features` shows no TLS provider.
   - All three tree commands must themselves exit 0 before their output counts as evidence; a failing tree command is a gate failure, not a pass.
7. Audit after: `cargo audit` must stay exit 0 with the same allowed-warning identity tuples (kind, crate, version, advisory-ID where present) as the baseline — 9 unmaintained + 5 yanked; full text in `/home/shared/tmp/wasmtime-family-51/audit-before.txt`. Tuple comparison, not counts and not crate/version pairs alone (a new informational advisory on an already-warned pair is a mismatch). Audit policy unchanged; any mismatch is `audit-regression` — a park, not a retry.

## Affected crates

`camel-component-wasm` (consumer), `camel-integration-test` (component-model paths), `camel-cli` (`feature_profiles` fixture), workspace `Cargo.toml` + `Cargo.lock`. Architectural boundary: WASM host seam only; no runtime/DSL/component-exec behavior change.

## Gates

Per mission order: `cargo build --workspace`, `cargo test --workspace --lib`, `cargo test -p camel-component-wasm`, `cargo test -p camel-integration-test --features wasm`, `cargo test -p camel-cli --test feature_profiles`, `cargo audit`, clippy on touched crates, `bash scripts/gates-local.sh` (transient `fleet-` unit with `--same-dir --wait` and explicit `-p Environment=` entries, launched and completed in-turn, `TMPDIR=/home/shared/tmp`, `SCCACHE_CACHE_SIZE=12G`, one sweep at a time — mission 708 is flying), `openspec validate` (delta-free change). Environment: `CARGO_TARGET_DIR=/home/shared/tmp/wasmtime-family-51/target`, cap 20 G (verify headroom before the sweep; if the volume cannot hold it, stop and report), final target size recorded in the park report, target dir deleted before parking.

## Risks

- 51 runtime behavioral drift in guest execution — mitigated by the wasm lanes + component-model paths being explicit gates; the prebuilt-guest suites stay CI-owned and are recorded as deferred-to-CI.
- `feature_profiles` fixture canonicalization: only the `wasmprinter feature "features"` edge should appear; any other delta is investigated, not rubber-stamped.
- Bless-round findings that contradict probe evidence are reconciled in this document (see the five-vs-seven note above) rather than silently absorbed.
