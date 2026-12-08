# camel-api-wasm-entropy

build(api): select the JS entropy source for camel-api on wasm32-unknown-unknown only

## Why

Trivial change — no spec breakdown needed. bd: rc-kbu4x.2. On
wasm32-unknown-unknown neither `rand` nor `uuid` can draw entropy: getrandom 0.4
selects its wasm backend by crate feature (`wasm_js`), and uuid 1.x hard-errors
without a source feature (`rng-getrandom`/`js`/`rng-rand`). Without this table a
wasm32-unknown-unknown build of camel-api fails to compile.

## What changes

- Add one target-gated dependencies table to `crates/camel-api/Cargo.toml`
  (`cfg(all(target_arch = "wasm32", target_os = "unknown"))`): `getrandom`
  with feature `wasm_js`, `uuid` with feature `rng-getrandom` (features union
  with the `[dependencies]` entries; no `serde` repeat).
- Document the target matrix and the JS/Node host runtime requirement in the
  same comment block.
- Native and WASI (wasip1/p2) closures are unchanged; no `Cargo.lock` change;
  no `src/` change.
