# Design: cargo-version-updates

## Spec impact — skip_specs: true

No requirement moves. This change absorbs the PR #88 dependency group
(11 direct bumps, 42 lock nodes) and fixes the clippy fallout those new
versions trigger. No capability, contract, or behaviour surface changes:
source edits are confined to lint-forced adaptations, each attributed to the
diagnostic that forced it. A bump that changes behaviour (not a lint or a
signature) is a STOP condition — park `blocked: behavioural-change` with the
evidence; that is a different change needing its own spec. `openspec validate`
stays clean with `skip_specs: true` in `.openspec.yaml`.

## Approach

Six ordered steps; each step's evidence lands in the park report.

1. **Apply the exact bump set** on top of main `7e04e200b`. Per direct crate:
   `cargo update -p <name> --precise <version>` (rmcp 3.12.1, rustls 0.23.48,
   surrealdb 4.0.2, http 1.6.0, fs4 1.1.1, rand 0.10.4, lettre 0.11.25, rcgen
   0.14.11, ureq 3.6.0, trybuild 1.0.126, wat 1.264.0). Cascades follow
   implicitly (surrealdb-*, wasm-encoder/wasmparser/wast, rmcp-macros,
   ureq-proto; new nodes wat 0.101.0, windows-numerics 0.101.0). Constraint:
   PR #88 is lock-only — if a manifest version requirement blocks a bump, that
   is a park (report it), never a local manifest edit. After the lock settles,
   diff against main and against the PR move set: exactly those 42 nodes, no
   more. Guard rails verified post-edit: `serde_json 1.0.157`,
   `getrandom 0.4.3` (camel-api edge), `uuid`/`uuid-rng-internal 1.29.3`
   intact; the unrelated `wasm-encoder/wasmparser 0.261.0` and `wast 35.0.2`
   nodes (wasmtime family) stay put.

2. **Reproduce, classify, and only then fix the clippy failure.** The CI
   step-9 failure cause is unknown by order (no logs were servable); do not
   presume the bumps caused it. Reproduce locally on the bumped tree:
   `cargo clippy --workspace --all-features --exclude camel-cli --exclude
   camel-component-kafka --exclude security-keycloak --exclude
   security-wasm-policy --all-targets -- -D warnings` (plus the registry's
   per-crate clippy variants) with
   `CARGO_TARGET_DIR=/home/shared/tmp/cargo-version-updates/target`. If the
   failure does NOT reproduce on the bumped tree, report that fact and make
   no speculative edits. For each reproduced diagnostic: classify
   lint-fix / signature-adaptation / behavioural. When attribution is
   unclear (is this diagnostic new because of a bump?), run the identical
   command, toolchain, and environment against unbumped `7e04e200b` and
   attribute by difference. Lint-fix and signature adaptation are in scope;
   every source change must name its diagnostic in the park. Behavioural →
   STOP and park. No fixes beyond what a diagnostic forces; no public API
   shape changes.

3. **Exercise the consumer crates** (test the consumer, not just the lock):
   surrealdb→`camel-component-surrealdb` + `camel-cli` surreal feature;
   rmcp→`camel-component-mcp`; rustls/http/rcgen/ureq→`camel-http`,
   `camel-auth`, `camel-platform-kubernetes`; lettre→`camel-component-mail`;
   wat→`camel-component-wasm`, `camel-bridge`; rand→`camel-api` (entropy
   evidence, step 5), `camel-processor` idempotent tests; fs4 is
   workspace-wide. Trybuild is the compile-fail gate for several crates and
   `--lib` does NOT run it: the harnesses live under `tests/`, so step 3 must
   actually run `cargo test -p camel-endpoint --test endpoint_macros_ui_tests`
   and `cargo test -p camel-auth --test seal_compile_fail` (or record the
   equivalent lanes that ran those targets). The AGENTS.md lane registry maps
   the consumers to explicit commands; `scripts/gates-local.sh` runs the
   lanes whose crates the diff touches — verify the touched-crate set
   actually triggers them, and run missing consumer lanes explicitly.

4. **Regenerate `fuzz/Cargo.lock`** with the pinned nightly from `flake.nix`
   `fuzzNightly` (expected `nightly-2026-09-24`; verify, do not trust), then
   prove CI's fuzz-lock-drift check: `cargo +nightly-2026-09-24 metadata
   --locked --format-version 1 --manifest-path fuzz/Cargo.toml` exits 0.
   Never regenerate with another toolchain; never touch `flake.nix`.

5. **Re-prove the wasm entropy evidence** with rand 0.10.4 (rand is the
   getrandom consumer, so the evidence MUST be re-proven after the bump):
   `cargo tree -p camel-api --locked --offline --target
   wasm32-unknown-unknown -e features -i getrandom` shows the `wasm_js`
   feature exactly once, with `rand` AND `uuid-rng-internal` as parents; and
   `cargo tree -p camel-api --locked --offline --target wasm32-wasip2` exits
   0 with zero `web-time|gloo|js-sys|wasm-bindgen` in its FORWARD package
   tree (the inverse `-i getrandom` tree is kept for
   wasm32-unknown-unknown only — on wasip2 it could miss a JS crate on
   another branch).

6. **Audit + gates.** `cargo audit` (report count; a new advisory caused by a
   bump is a finding). `bash scripts/gates-local.sh` in a transient
   `systemd-run --user --unit=gates-cargo-version-updates --collect` unit with
   `TMPDIR=/home/shared/tmp`, polled in this turn; plus `cargo build
   --workspace`, `cargo test --workspace --lib`. Record every exit code.

## Phases

Single delivery phase — all six steps are one ordered task list under STAGE 3.

## Constraints (from the mission order)

- Do NOT change behaviour to make a lint pass; do NOT change public API shapes.
- Do NOT touch `.opencode/*`, `.github/*`, `openspec/*` (outside this change
  dir), ADRs, or `flake.nix`.
- Do NOT bump `serde_json`, `getrandom`, or `uuid` beyond what main already has.
- Do NOT merge, push, archive, or close bd — park at the merge gate.
- Never end a turn with a detached build/test; foreground or poll in-turn.
- Environment: `CARGO_TARGET_DIR=/home/shared/tmp/cargo-version-updates/target`
  (cap 30 G; report final size), `TMPDIR=/home/shared/tmp`.

## Risk register

- **Lock drift beyond the PR set**: cascaded `cargo update` may pull extra
  nodes. Mitigation: per-crate `--precise` only; post-edit diff audited
  node-by-node against the 42-move table.
- **serde_json regression**: the PR base predates the local 1.0.157 security
  fix; any lock operation could silently downgrade it. Mitigation: explicit
  post-edit assertion.
- **Wasm edge loss**: rand 0.10.4 changes getrandom feature unification.
  Mitigation: step 5 evidence is a hard gate.
- **Behavioural bump**: any diagnostic that requires a semantic change stops
  the mission (park with evidence).
- **Fuzz lock toolchain mismatch**: only the pinned nightly regenerates;
  drift check is the proof.
