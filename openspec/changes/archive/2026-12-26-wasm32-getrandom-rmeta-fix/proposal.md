# Proposal: wasm32-getrandom-rmeta-fix

## Why

The `wasm32 kernel check` CI job fails on `main` since the rc-u5tld lock
update (`b1dbf1750`): compiling `ahash 0.8.17` for `wasm32-unknown-unknown`
fails with `error[E0464]: multiple candidates for rmeta dependency getrandom
found` because `Cargo.lock` records `ahash` depending on BOTH `getrandom
0.3.4` and `getrandom 0.4.4`. On `wasm32` targets, `ahash 0.8.17` has a
non-optional `cfg(target_arch = "wasm32")` edge on `getrandom ^0.4` plus the
optional `runtime-rng` edge on `getrandom >=0.3.1, <0.5`; with both edges
resolved to different versions, rustc sees two `getrandom` rmeta candidates
and the job fails. The blessed `wasm-kernel-compilation` spec explicitly
sanctions the fix shape ("the `cargo update -p ahash` result in which `ahash`
drops its `getrandom 0.3.4` edge and `tempfile` moves its `getrandom` edge
from `0.3.4` to `0.4.4`") — `main` currently violates that requirement.

## What Changes

- Run `cargo update -p ahash --precise 0.8.17` in the repo: `ahash` drops its
  `getrandom 0.3.4` edge (keeps `getrandom 0.4.4`, which satisfies both its
  manifest edges), and `tempfile 3.27.0` unifies its optional
  `getrandom >=0.3.0, <0.5` edge onto the already-selected `0.4.4`.
  `getrandom 0.3.4` stays in the lock for its strict consumers (bcrypt,
  jsonschema, jsonschema-value, rand_core 0.9.5, referencing, surrealdb,
  surrealdb-core, surrealdb-types).
- No source, manifest, workflow, or audit-allowlist changes. The CI job's
  eight commands stay exactly as they are.

Explicitly excluded: disabling/weakening the CI job, editing
`.github/workflows/ci.yml`, reverting the rc-u5tld upgrade, changing the
`.cargo/audit.toml` contract.

## Acceptance criteria

- Reproduction before the fix: `cargo check -p camel-processor --target
  wasm32-unknown-unknown` with `RUSTFLAGS='--cfg getrandom_backend="wasm_js"'`
  exits 101 with `E0464: multiple candidates for rmeta dependency getrandom
  found` naming two `libgetrandom-*.rmeta` candidates (baseline log kept).
- After the fix, all eight `wasm32 kernel check` job commands exit 0, run
  locally with rustc 1.101.0 (CI's toolchain) via a temporary sysroot wrapper
  built from `/nix/store` rustc 1.101.0 + wasm32-unknown-unknown +
  wasm32-wasip2 std. No pass is claimed for any command that could not run
  locally.
- `Cargo.lock` package set is unchanged (no crate added or removed); the only
  edge diffs are the spec-sanctioned `ahash`/`tempfile` getrandom moves.
- `cargo metadata --locked` succeeds (lock/manifest consistency).
- `cargo build --workspace`, `cargo test --workspace --lib`, `cargo audit`,
  `cargo fmt --check --all`, clippy for touched crates (none — lock-only),
  `cargo xtask lint-*` per the AGENTS.md gate registry via
  `bash scripts/gates-local.sh` pass with N/A gates enumerated.
- `openspec validate wasm32-getrandom-rmeta-fix --type change --json` is valid
  with `skip_specs: true`.

## Risk budget

Acceptable: the two spec-sanctioned lock edges move. Native closure
stability is evidenced by the locked before/after normalized feature-tree
comparisons (native workspace, `camel-auth`, and both `camel-cli` profile
roots all IDENTICAL — see design.md "Closure-stability evidence"), not by
package counts or build success; the one per-root divergence outside the
protected roots (standalone native `camel-processor` loses `getrandom
0.3.4` through the sanctioned ahash edge move) is documented in design.md.
Out of bounds: workflow edits, audit-allowlist edits, job weakening,
deleting coverage, production behavior changes (none are possible — no
source file changes; the RNG-version switch inside `ahash`/`tempfile` is
an upstream-resolution consequence of the sanctioned edges, API-stable at
both call sites).
