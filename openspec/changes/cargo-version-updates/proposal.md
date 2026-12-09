# Proposal: cargo-version-updates

## Why

Dependabot opened PR #88 ("bump the cargo-version-updates group across 1
directory with 11 updates") on the 2026-12-08 17:10 push. The group carries
security-adjacent patch/minor bumps that main should absorb: rustls 0.23.48,
http 1.6.0, ureq 3.6.0, surrealdb 4.0.2, rand 0.10.4, among others. The PR's
CI shows `clippy` failing at the PR head — the cause is unknown (no logs were
servable); the failure must be reproduced locally and classified before any
edit, and if it does not reproduce on the bumped tree nothing is changed
speculatively. The group must land on top of local main, which is
newer than the PR base (it already carries `serde_json 1.0.157` and the
camel-api wasm entropy edges), with the clippy fallout fixed and attributed.

bd: rc-v0mqt (chore, p2, in_progress — this mission).

## What Changes

- `Cargo.lock` only (PR #88 is lock-only, single file, +118/−103): the exact
  bump set below, applied per crate with `cargo update -p <name> --precise
  <version>`; cascades follow (surrealdb-* subcrates, wasm-tools family,
  rmcp-macros, ureq-proto; new nodes `wat 0.101.0`, `windows-numerics 0.101.0`).
  Direct bumps: rmcp 3.12.0→3.12.1, rustls 0.23.46→0.23.48, surrealdb
  4.0.1→4.0.2, http 1.5.0→1.6.0, fs4 1.1.0→1.1.1, rand 0.10.3→0.10.4, lettre
  0.11.24→0.11.25, rcgen 0.14.10→0.14.11, ureq 3.5.2→3.6.0, trybuild
  1.0.125→1.0.126, wat 1.263.0→1.264.0.
- Clippy fallout fixes on the bumped tree, only if the failure reproduces
  there: minimal, every source change names the lint/diagnostic that forced
  it; when attribution is unclear, the same command/toolchain/environment is
  compared against unbumped `7e04e200b` to establish that the bump caused the
  diagnostic. No behaviour change, no public API shape change.
- `fuzz/Cargo.lock` regenerated with the pinned nightly (`nightly-2026-09-24`,
  `flake.nix` `fuzzNightly`) and proven `--locked` (CI fuzz-lock-drift,
  rc-v6xeu).
- Excluded (must not move): `serde_json` (stays 1.0.157, local security fix),
  `getrandom` (stays 0.4.3 on the camel-api edge), `uuid`/`uuid-rng-internal`
  (stay 1.29.3), everything outside the PR's move set, `.opencode/*`,
  `.github/*`, `openspec/*`, ADRs, `flake.nix`.

## Acceptance criteria

- `git diff main -- Cargo.lock` shows exactly the PR's move set (42 nodes) and
  nothing else; `serde_json 1.0.157`, `getrandom 0.4.3`, `uuid`/`uuid-rng-internal
  1.29.3` survive.
- `cargo build --workspace`, `cargo clippy` (registry gates) and
  `cargo test --workspace --lib` pass on the bumped tree.
- Consumer lanes of every bumped crate pass (surrealdb→camel-component-surrealdb/
  camel-cli surreal, rmcp→camel-component-mcp, rustls/http/rcgen/ureq→camel-http/
  camel-auth/camel-platform-kubernetes, lettre→camel-component-mail,
  wat→camel-component-wasm/camel-bridge, rand→camel-api/camel-processor).
- `cargo +nightly-2026-09-24 metadata --locked --format-version 1
  --manifest-path fuzz/Cargo.toml` exits 0.
- Wasm entropy evidence re-proven with rand 0.10.4: `cargo tree -p camel-api
  --locked --offline --target wasm32-unknown-unknown -e features -i getrandom`
  shows the `wasm_js` feature exactly once with `rand` AND `uuid-rng-internal`
  as parents; `cargo tree -p camel-api --locked --offline --target
  wasm32-wasip2` exits 0 and its FORWARD package tree contains zero
  `web-time|gloo|js-sys|wasm-bindgen` (the inverse `-i getrandom` tree could
  miss a JS crate on another branch, so the wasip2 check is the forward tree).
- `cargo audit` runs; the advisory count is reported in the park (a new
  advisory caused by a bump is a finding, not an exemption).
- Trybuild compile-fail harnesses actually run: `cargo test -p camel-endpoint
  --test endpoint_macros_ui_tests` and `cargo test -p camel-auth --test
  seal_compile_fail` (both live under `tests/`, invisible to `--lib`).
- `bash scripts/gates-local.sh` exit 0 under a transient unit polled in-turn,
  `TMPDIR=/home/shared/tmp`.

## Risk budget

- Patch/minor bumps only, exactly the PR's set. Acceptable risk: clippy lints
  and type/signature adaptations in non-public code paths.
- Out of bounds: behavioural changes (STOP, park `blocked: behavioural-change`
  with evidence), public API shape changes, any bump outside the PR set,
  manifest edits (PR #88 is lock-only — a constraint conflict is a park, not a
  local manifest "fix").
