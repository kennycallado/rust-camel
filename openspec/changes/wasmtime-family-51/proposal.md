# Proposal: wasmtime-family-51

## Why

The workspace pins the wasmtime family as one lockstep block (`wasmtime = "=50.0.4"` + 25 features, `wasmtime-wasi = "=50.0.4"`, `Cargo.toml:314-315`). Dependabot PR #83 tried to move `wasmtime-wasi` alone to 51.0.1 and failed 9 checks: single-crate bumps mix family versions and are unmergeable by construction. The family must move as one change or not at all. bd: rc-62fsh.

The 50.0.4 bump was itself a security mission (audit 14 → 0); 51.x needs the same treatment: move the family together, prove no audit regression, keep the WASM sandbox lanes green, and keep the TLS-provider invariants of ADR-0106 intact.

## What Changes

- Bump the two workspace pins at `Cargo.toml:314-315` from `=50.0.4` to `=51.0.1` (newest 51.x, both `wasmtime` and `wasmtime-wasi`; confirmed published and not yanked).
- Refresh `Cargo.lock` via `cargo update` on the two pinned roots. Verified probe resolution (scratch manifest, exact same 25 features): **19 family packages** move to 51.0.1, **13 `cranelift-*` crates** move 0.137.4 → 0.138.1 (forced transitive), **7 wasm-tools transitives** move their 0.261.0 lock entries to 0.263.0 (`wasm-compose`, `wasm-metadata`, `wasmprinter`, `wit-component`, `wit-parser`, plus the separate 0.261.0 entries of `wasmparser` and `wasm-encoder`). Retained unchanged: the 0.264.0 entries of `wasmparser` and `wasm-encoder` (the lock legitimately carries both lines), `wat` 1.264.0, `wasmtimer` 0.4.3 (pulled by surrealdb, not wasmtime), `wasm-bindgen` 0.2.130. No package leaves the lock because of this move; the minimal probe lock omits workspace-side packages (surrealdb tree, wasm-bindgen-futures, wit-bindgen), which is a probe artifact, not a lock delta.
- No feature-set changes: all 25 selected features resolve unchanged in 51.0.1 (`wat` included — it is an implicit feature of the optional `wat` dependency, absent from crates.io feature maps for both 50.0.4 and 51.0.1, and resolves in the probe). The design permits no feature edits at all.
- Source code changes only where a 51 API break mechanically requires them (expected: none to a handful of call sites in `camel-component-wasm`; cap is a handful — anything larger parks with an inventory instead of migrating blind, and the mission never merges or pushes).
- Regenerate the `feature_profiles` golden fixture through its documented pipeline. Expected canonical delta: the `wasmprinter feature "features"` edge added by the 51 family. Any other package or feature delta in the regenerated fixture is investigated, not rubber-stamped.
- Explicitly excluded: feature-set edits, source refactors, `.opencode/*`, `.github/*`, `flake.nix`, ADR edits, PR #83 (close with a pointer at merge time, handled by the human).

## Acceptance criteria

- No mixed family: all 19 `wasmtime*`/`pulley*`/`wiggle*` lock entries at 51.0.1 after the move; the 13 `cranelift-*` at 0.138.1; the inventory of every moved package (family vs forced transitive) recorded.
- `cargo audit` exit 0 after the move with the same allowed-warning set as before (baseline: exit 0, 14 allowed warnings — 9 unmaintained + 5 yanked, identities recorded in `audit-before.txt`). Comparison is by warning identity tuple (kind, crate, version, advisory-ID where present), not by count or crate/version pair alone; audit policy unchanged; any mismatch stops the mission (`audit-regression`).
- WASM lanes: `cargo test -p camel-component-wasm` passes (own tests + src cfg(test)); `cargo test -p camel-integration-test --features wasm` builds and passes the component-model paths. The wasm32-wasip2 guest lanes with prebuilt guests and `-- --ignored` targets stay CI-owned (AGENTS.md exclusion).
- ADR-0106 invariants hold: `cargo tree --workspace -e features | grep -c 'rustls feature "ring"'` prints 0, cross-checked on an all-features tree where the rustls edges demonstrably exist; both tree commands must themselves exit 0 before a count of 0 counts as evidence; `cargo tree -p camel-api --target wasm32-unknown-unknown -e features` shows no TLS provider.
- Closure oracle: `cargo test -p camel-cli --test feature_profiles` green, with the fixture regenerated via the documented pipeline and only the expected delta (`wasmprinter feature "features"` edge).
- All order gates recorded with exit codes; `scripts/gates-local.sh` exit 0.

## Risk budget

- Acceptable: mechanical API adaptations in `camel-component-wasm` / `camel-integration-test` limited to a handful of call sites, each recorded in the change's design notes; above the cap → park with inventory.
- Not acceptable: mixed family versions, silent feature drops, blind migrations of large inventories, audit regressions, ring/aws-lc provider drift (ADR-0106), merge or push from the mission (park at the merge gate is the terminal state).
- Fallback: `@experts/e_gpt` blessing first, single `@experts/e_glm` fallback per the mission order.
