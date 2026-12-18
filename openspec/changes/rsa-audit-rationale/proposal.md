# Proposal: rsa-audit-rationale

## Why

Dependabot alert #30 (RUSTSEC-2023-0071, rsa Marvin Attack, GHSA-c38w-74pg-36hr) is covered by an
`.cargo/audit.toml` ignore whose rationale is stale: it cites `surrealdb-core 3.2.4 -> jsonwebtoken
10.4.0` and says "remove once surrealdb's jsonwebtoken moves to 11". That condition is already met —
the lock carries `jsonwebtoken 11.1.0` — yet `rsa 0.9.10` remains in the lock, pulled only on the
wasm32 target where `surrealdb-core 4.1.0` selects jsonwebtoken's `rust_crypto` feature. The entry
cannot be removed and its text no longer matches the graph. bd: rc-z3b1r.

## What Changes

One file gets edited: `.cargo/audit.toml` — the RUSTSEC-2023-0071 comment block is rewritten to the
current facts (chain `surrealdb-core` AND `surrealdb-expr` 4.1.0 -> `jsonwebtoken 11.1.0` feature
`rust_crypto` -> `rsa 0.9.10`, wasm32-only; the checked host graphs carry zero `rsa`;
`camel-auth`/`camel-bundles`/`camel-test` use the `aws_lc_rs` crypto backend; jsonwebtoken 11
auto-selects neither `CryptoProvider` when both features unify, so nothing in the checked graphs
routes RSA operations to the `rsa` crate automatically — explicit `install_default()` remains
possible, so the claim is scoped to automatic selection; rust-camel does not call `rsa`-crate
private-key operations — the repo's RSA key material includes, non-exhaustively, PKCS#8 fixtures
in camel-auth/camel-bundles/camel-test (used to SIGN test JWTs under cfg(test)/tests) and
checked-in JMS/CXF/XML `application.yml` TLS placeholders; none of it is passed to the `rsa`
crate). The SurrealDB component's own auth is described from source, not server behaviour:
embedded `mem://` endpoints run with authentication disabled (no signin); remote endpoints use
`signin(Root{username,password})` — a username/password exchange. The SDK may store and resend
a server-issued access token as bearer auth (opaque carriage); the source read shows no
client-side RSA signing or verification, and no claim is made about SurrealDB server
internals. The removal condition is restated: the lock entry clears only when BOTH
`surrealdb-core` and `surrealdb-expr` stop pinning `jsonwebtoken 11`/`rust_crypto` on wasm —
concretely, when the versioned check `cargo tree -i rsa@0.9.10 --workspace --target
wasm32-unknown-unknown` fails with "did not match any packages" (exit 101) AND `Cargo.lock`
contains no `rsa` version affected by RUSTSEC-2023-0071 (exit 101 checks only `rsa@0.9.10`;
the advisory's patched line is >= 0.10.0) — or the workspace can move to `jsonwebtoken 12`
(rsa ^0.10) once those pins allow it. The `ignore` list itself is unchanged.

Explicitly excluded: any `Cargo.toml`/`Cargo.lock` edit (no dependency bump in this change), ADR
edits, `.opencode/*`, `.github/*`, `flake.nix` edits, new lint machinery. Docs need no edit — a
repo-wide grep found no doc stating the old chain. A bd follow-up tracks the removal path.

`skip_specs: true` — config/rationale-only change, no behavioral delta.

## Acceptance criteria

- `.cargo/audit.toml`: the RUSTSEC-2023-0071 block states the current chain and versions (both
  `surrealdb-core` and `surrealdb-expr` on the wasm path), the host-graph-zero-rsa fact scoped to
  the checked graphs, the `aws_lc_rs` backend choice, the jsonwebtoken both-features
  no-auto-provider behavior (with explicit `install_default()` still possible), the re-scoped
  key-material claim (rust-camel does not call `rsa`-crate private-key operations; the repo's
  RSA key material is listed as non-exhaustive examples — PKCS#8 test fixtures incl. test JWT
  signing, JMS/CXF/XML `application.yml` placeholders — never "holds no RSA private key"), the
  SurrealDB modes statement from the source-read probe (embedded `mem://` auth disabled;
  remote `signin(Root)`; SDK may resend a server-issued token as bearer auth; no client-side
  RSA signing/verification shown; no server-behaviour claims), the rustls TLS note
  (production RSA key material goes to rustls's crypto provider, not the `rsa` crate), and the
  corrected removal condition (both SurrealDB crates must clear their pins, verified by the
  versioned check `cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown`
  failing with exit 101 — which checks only that version — plus confirmation that
  `Cargo.lock` contains no `rsa` version affected by RUSTSEC-2023-0071; an empty unversioned
  tree is explicitly NOT sufficient). Distinct
  terms: jsonwebtoken's crypto backend (`CryptoProvider`) vs camel-auth's
  `JwtValidator`/`JwksProvider`. Every other advisory block and the `ignore` array stay
  byte-identical.
- Evidence (commands + outputs) is recorded in `design.md`: host `cargo tree -i rsa --workspace`
  (default and `--all-features`) empty; wasm32 inverse tree shows the chain ("resolves in the
  checked wasm32 dependency graph", not "compiles"); surrealdb-core AND
  surrealdb-expr 4.1.0 manifest stanzas quoted; workspace/crate jsonwebtoken declarations quoted;
  the repo's RSA key material listed as non-exhaustive examples with the per-crate usage scope
  stated; the `pool_factory.rs` source-read probe recorded (embedded `mem://` auth disabled;
  remote `signin(Root)`).
- `cargo audit` exits 0 with the new text.
- Removal analysis in `design.md` states whether a workspace `jsonwebtoken` 11 -> 12 bump clears
  the lock (it does not while BOTH surrealdb-core AND surrealdb-expr pin 11 on wasm), what API
  compat would need checking, and notes a CI closure-assertion idea as follow-up only. A bd
  follow-up issue exists.
- `bash scripts/gates-local.sh` exits 0 (actual gate results and CI-owned skips recorded; no
  component lanes were triggered) and `openspec validate rsa-audit-rationale --type change
  --json` passes.

## Risk budget

Rationale text only; no source, no lock, no behavior. Worst case: `cargo audit` rejects the edited
block — caught by the acceptance run before review. The ignore set is untouched, so no advisory
changes from ignore to fail mode.
