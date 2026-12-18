# Tasks: rsa-audit-rationale

Single-phase change (conductor fallback route per e_opus ruling 2026-12-18; spec gate
SEMANTIC-STOP recorded in `.bless.json`). Evidence source: `design.md` (E1–E10 + probe
section). The `ignore` array and every non-0071 advisory block stay byte-identical.

## `.cargo/audit.toml`

### Task 1.1: Rewrite the RUSTSEC-2023-0071 comment block

**Files:**
- `.cargo/audit.toml` (modified — comment lines only)

**Steps:**
1. Open `.cargo/audit.toml`. Locate the RUSTSEC-2023-0071 comment block: the lines from
   `# RUSTSEC-2023-0071 (rsa, Marvin Attack) — non-applicable in rust-camel.` up to (but not
   including) the blank `#` line that precedes `# RUSTSEC-2026-0249 (smartstring, ...)`.
2. Delete exactly those lines and insert, in their place, this block verbatim (76-col wrap,
   `#`-prefixed):
   `# RUSTSEC-2023-0071 (rsa 0.9.x, Marvin Attack) — not reachable from rust-camel`
   `# code on the checked host graphs (default and --all-features): both`
   `# \`cargo tree -i rsa --workspace\` and \`cargo tree -i rsa --workspace`
   `# --all-features\` print nothing (exit 0). The crate only resolves in the`
   `# checked wasm32 dependency graph: \`rsa 0.9.10\` via jsonwebtoken 11.1.0's`
   `# \`rust_crypto\` feature, enabled by surrealdb-core AND surrealdb-expr 4.1.0`
   `# on cfg(target_family = "wasm") (verified: \`cargo tree -i rsa --workspace`
   `# --target wasm32-unknown-unknown\`, exit 0, tree starts rsa v0.9.10 <-`
   `# jsonwebtoken v11.1.0). With both backends enabled on that node,`
   `# jsonwebtoken 11.1.0 auto-selects neither CryptoProvider (its`
   `# src/crypto/mod.rs:93-129); without an explicit`
   `# CryptoProvider::install_default() the fallback provider panics at first`
   `# signer/verifier use. Dependency resolution does not establish that the`
   `# wasm32 workspace builds; CI builds only detached wasm32-wasip2 guest`
   `# crates (own [workspace], no jsonwebtoken). rust-camel does not call the`
   `# affected \`rsa\` crate: camel-auth's RS256 goes through jsonwebtoken's`
   `# aws_lc_rs CryptoProvider — distinct from camel-auth's own JwtValidator /`
   `# JwksProvider traits (verification types, not crypto backends). Production`
   `# RSA private-key material exists (rustls TLS in camel-http accepts`
   `# operator-supplied keys) but feeds rustls's crypto provider, not the \`rsa\``
   `# crate. The repo contains RSA PEM test fixtures and config placeholders,`
   `# for example PKCS-8 fixtures in camel-auth/camel-bundles/camel-test (used`
   `# to sign test JWTs in cfg(test)/tests) and JMS/CXF/XML application.yml`
   `# placeholders; this list is not exhaustive; none are passed to the \`rsa\``
   `# crate. SurrealDB access, from pool_factory.rs source: embedded \`mem://\``
   `# endpoints run an embedded instance with authentication disabled (no root`
   `# user, signin skipped); remote endpoints (ws/wss/http/https) use`
   `# signin(Root{username,password}) — the SDK may store and resend a`
   `# server-issued access token as bearer auth; the source read shows no`
   `# client-side RSA signing or verification. Remove this entry when BOTH`
   `# surrealdb-core and surrealdb-expr stop pinning jsonwebtoken 11 /`
   `# rust_crypto on wasm: verify with the versioned check`
   `# \`cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown\``
   `# failing with "did not match any packages" (exit 101). An empty`
   `# unversioned inverse tree is insufficient. Exit 101 checks only`
   `# \`rsa@0.9.10\`. Before removing the ignore, also confirm that`
   `# \`Cargo.lock\` contains no \`rsa\` version affected by RUSTSEC-2023-0071.`
3. Run `git diff -- .cargo/audit.toml` and confirm every hunk falls inside the 0071 block
   region (between `# RUSTSEC-2023-0071` and `# RUSTSEC-2026-0249`). No other byte of the
   file changes — in particular the `ignore = [...]` line and the 0249/0387/0459/0620 blocks.

**Tests:** (executable spec — comment-only change, no Rust tests)
- `audit_ignore_unchanged`: worktree clean at task start → run
  `git diff -- .cargo/audit.toml | grep -E '^[+-]ignore'` → assert: empty output (the
  `ignore` array line is byte-identical).
- `block_content_swapped`: after step 2 → run
  `sed -n '/RUSTSEC-2023-0071/,/RUSTSEC-2026-0249/p' .cargo/audit.toml` → assert: output
  contains `wasm32-unknown-unknown`, `rsa@0.9.10`, `exit 101`, `JwtValidator`, and does NOT
  contain `surrealdb-core 3.2.4`, `jsonwebtoken 10.4.0`, `holds no RSA private key`,
  `non-applicable in rust-camel.` (stale/forbidden phrasings gone from THIS block only —
  other blocks legitimately keep their text).
- `cargo_audit_accepts`: after step 2 → run `cargo audit` (env:
  `CARGO_TARGET_DIR=/home/shared/tmp/rsa-audit-rationale/target TMPDIR=/home/shared/tmp`) →
  assert: exit 0, `11 allowed warnings` unchanged.

**Acceptance:**
- `git diff -- .cargo/audit.toml` touches only comment lines inside the 0071 block region.
- `git diff -- .cargo/audit.toml | grep -E '^[+-]ignore'` is empty.
- `cargo audit` exits 0.
- No file other than `.cargo/audit.toml` is modified by this task (`git status --short`
  shows only `.cargo/audit.toml` plus the pre-existing openspec/changes artifacts).

- [x] 1.1

## Verification & follow-up

### Task 2.1: Verification, gates, bd follow-up

**Files:**
- `.cargo/audit.toml` (verification target, no further edit)
- bd issue created from repo root (no repo file)

**Steps:**
1. Run `cargo audit` with `CARGO_TARGET_DIR=/home/shared/tmp/rsa-audit-rationale/target
   TMPDIR=/home/shared/tmp` from the worktree → record exit code (must be 0).
2. Run `openspec validate rsa-audit-rationale --type change --json` from the worktree →
   assert `valid: true`.
3. Run the local gate sweep as a transient systemd unit polled in-turn:
   `systemd-run --user --unit=gates-rsa-audit-rationale nix develop -c bash
   scripts/gates-local.sh` from the worktree; poll `systemctl --user is-active
   gates-rsa-audit-rationale` and read the journal until exit; record the exit code, the
   actual gate results and the CI-owned skips. No component lanes are triggered (no Rust
   touched).
4. From repo root `/home/kenny/dev/rust-camel` run:
   `bd create "Track rsa removal path: jsonwebtoken 12 evaluation + surrealdb-core/surrealdb-expr rust_crypto pin watch" --description="Follow-up from rc-z3b1r / change rsa-audit-rationale. Removal trigger for the RUSTSEC-2023-0071 audit.toml ignore: BOTH surrealdb-core AND surrealdb-expr stop pinning jsonwebtoken 11/rust_crypto on wasm32 (checked with versioned cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown, exit 101 on absence; exit 101 checks only that version — also confirm Cargo.lock contains no rsa version affected by RUSTSEC-2023-0071, patched line >= 0.10.0, before removing). Also evaluate workspace jsonwebtoken 11 -> 12 bump (rsa ^0.10) API compat in camel-auth/camel-bundles/camel-test; a workspace bump alone does not clear the lock while the SurrealDB pins stand. CI closure-assertion idea: fail builds if host-target inverse trees contain rsa." -t task -p 3 --deps discovered-from:rc-z3b1r --json` → record the new issue id.
5. Mark `- [x] 1.1` and `- [x] 2.1` in this file as each completes.

**Tests:** (verification commands, no Rust tests)
- `cargo_audit_rc0`: step 1 → assert exit 0.
- `openspec_valid`: step 2 → assert `valid: true` in JSON output.
- `gates_exit0`: step 3 → assert sweep exit 0 (actual gate results and CI-owned skips
  recorded in the park report).
- `bd_followup_exists`: step 4 → assert JSON output contains a new issue id with
  `discovered-from:rc-z3b1r`.

**Acceptance:**
- `cargo audit` exit 0 recorded.
- `openspec validate` reports `valid: true`.
- Gate sweep exit 0 recorded with the actual gate results and CI-owned skips.
- bd follow-up issue id recorded.

- [x] 2.1
