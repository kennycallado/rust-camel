# Proposal: prepare-machinery-extract

## Why

`crates/camel-cli/src/compile/runtime.rs` grew to 3238 lines. 521 lines of it (block
364–884) — the pre-boot asset preparation and substitution machinery — are self-contained: they depend
on the store model, the manifest, and the confined materialization module, not on the
runtime boot/dispatch paths. Auditing the security-critical substitution engine (path-safety
enforcement, percent-encoding, span rewriting) inside a boot/runtime file is hard: reviewers
must wade past self-detect, signature, trust, and lifecycle code. bd: **rc-s3t4w**
(r_glm task 3.2 review minor from the r2embed work).

## What Changes

- New `crates/camel-cli/src/compile/prepare.rs` receives, byte-identical (pure move):
  `URI_SITE_SET`, `PrepareError` (+ `Display`/`Error` impls), `asset_diagnostic_path`,
  `populate_asset_registry`, `enforce_substitution_path_safety`, `apply_span_rewrites`,
  `rewrite_store_entries`, `embedded_ref` (both `grpc`/non-`grpc` cfg variants),
  `push_replacement`, `prepare_embedded_assets`, `prepare_embedded_assets_with_candidates`
  — runtime.rs lines 364–884.
- `runtime.rs` keeps the decided swap point (`prepare_embedded_assets` call in
  `run_embedded_document_code`, line ~1469) and re-imports moved items; `mod tests` in
  runtime.rs stays byte-for-byte unchanged (re-imported names keep `super::...` paths
  resolving; test-only bindings are `#[cfg(test)]` uses).
- Three external call sites repoint by path only: `store.rs:66`, `trailer.rs:514`,
  `trailer.rs:515` (`super::runtime::asset_diagnostic_path` → `super::prepare::`).
  `compile/mod.rs` declares `mod prepare;` with a module-doc bullet. The camel-cli
  zone map (`crates/camel-cli/CONTEXT.md:164-170`) is corrected: `compile::runtime`
  keeps the boot seam and materialization-guard lifetime; `compile/prepare` owns
  registry population and substitution.
- Visibility widens only as required by the new module boundary (`pub(super)`/unchanged
  `pub(crate)`); no renames, no signature changes, no behavior change.
- Single crate affected: `camel-cli`. No spec canon edit (`skip_specs: true`); the one
  `openspec/specs/` mention of `runtime.rs` (cli-feature-profiles, `--version` path) refers
  to code that stays in runtime.rs.

## Acceptance criteria

- `prepare.rs` exists; runtime.rs block 364–884 is gone; the executable move check
  passes (only `pub(super)` additions + rustfmt whitespace differ from the base block).
- `cargo test -p camel-cli --lib compile::` green with test sources unchanged, PLUS the
  non-grpc fallback proof `cargo test -p camel-cli --lib --no-default-features
  --features flavor-slim compile::` green.
- Compile suites green: `compiled_asset_roundtrip_test`, `compile_asset_test`, camel-cli
  lane row; clippy/fmt/gates-local green.
- `openspec validate prepare-machinery-extract --type change` passes with `skip_specs: true`.

## Risk budget

- Acceptable: doc-comment repoints (runtime.rs module docs, policy.rs prose mentions).
- Out of bounds: any behavior change, renames, signature changes beyond visibility,
  touching other crates, editing `.opencode/*`, `.github/*`, `flake.nix`, ADRs.
