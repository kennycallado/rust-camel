# Design: rsa-audit-rationale

## Glossary (expert fix 1)

- **Crypto backend** = jsonwebtoken's `CryptoProvider` (the `rust_crypto` / `aws_lc_rs` crate
  features and their provider implementations). This is a dependency-graph and crate-level
  concept.
- **`JwtValidator` / `JwksProvider`** = camel-auth's own verification/keysupply traits
  (`crates/services/camel-auth/CONTEXT.md`); they sit above whichever jsonwebtoken crypto
  backend is compiled. Claims about "verification uses public material" are about the
  `JwtValidator`/`JwksProvider` flow; claims about which crate implements RSA math are about
  the crypto backend. The two are never conflated in this document or in the audit.toml text.

## Goal

Refresh the RUSTSEC-2023-0071 rationale in `.cargo/audit.toml` to the current graph facts and
record the non-reachability proof. Rationale-only change: `skip_specs: true` (config/rationale
change, no behavioral change; the ignore set and every other advisory block stay byte-identical).

## Evidence (recorded 2026-12-18, worktree cut from main 9cf49f1ac)

All commands run from the worktree; `cargo tree` resolves against the committed `Cargo.lock`.

**E1 — host default graph: zero `rsa`.**
`cargo tree -i rsa --workspace` → `warning: nothing to print.`, exit 0.

**E2 — host `--all-features` graph: zero `rsa`.**
`cargo tree -i rsa --workspace --all-features` → `warning: nothing to print.`, exit 0.

**E3 — wasm32 graph resolves `rsa 0.9.10` through jsonwebtoken's `rust_crypto` feature.**
`cargo tree -i rsa --workspace --target wasm32-unknown-unknown` exits 0. The inverse tree starts
with `rsa v0.9.10` and `jsonwebtoken v11.1.0`.

**E3d — direct consumers of `jsonwebtoken` (identical on host and wasm32):**
`camel-auth`, `surrealdb-core`, `surrealdb-expr`, `camel-bundles`, `camel-test`.

**E4 — BOTH `surrealdb-core` AND `surrealdb-expr` 4.1.0 select the backend per target family**
(registry manifests, `Cargo.toml`; both consumers carry the identical pair of stanzas):

```toml
[target.'cfg(not(target_family = "wasm"))'.dependencies.jsonwebtoken]
version = "11.1.0"
features = ["use_pem", "aws_lc_rs"]
default-features = false

[target.'cfg(target_family = "wasm")'.dependencies.jsonwebtoken]
version = "11.1.0"
features = ["use_pem", "rust_crypto"]
default-features = false
```

`rust_crypto` is the feature that introduces `rsa`: jsonwebtoken 11.1.0's manifest defines
`rust_crypto = ["dep:ed25519-dalek", "dep:hmac", "dep:p256", "dep:p384", "dep:rand", "dep:rsa", "dep:sha2"]`.

**E5 — workspace declaration (workspace `Cargo.toml:197`):**
`jsonwebtoken = { version = "11", features = ["aws_lc_rs"] }`. Consumers
`camel-auth/Cargo.toml:24`, `camel-bundles/Cargo.toml:80`, `camel-test/Cargo.toml:123` all use
`jsonwebtoken.workspace = true` — none enable `rust_crypto`. On host targets, no consumer enables
`rust_crypto`, so `rsa` does not appear in either checked host graph (locked, default and
`--all-features`; E1/E2).

**E6 — Backend selection in jsonwebtoken 11.1.0** (`src/crypto/mod.rs:93-129`). The checked host
graphs enable `aws_lc_rs` alone. The checked wasm32 graph enables both `aws_lc_rs` and
`rust_crypto` on the same node. With both features enabled, jsonwebtoken auto-selects neither
backend. Unless the application installs a provider explicitly with
`CryptoProvider::install_default()`, the fallback provider panics when its signer or verifier
factory is called. Dependency resolution does not establish that the wasm32 workspace builds.

**E7 — CI never builds the workspace wasm32 graph.** The only wasm32 in CI
(`ci.yml:621,641`) builds detached guest crates (`wasm32-wasip2`) under
`crates/components/camel-component-wasm/tests/fixtures/*`, each with its own empty
`[workspace]` and no jsonwebtoken/camel-auth dependency. The workspace
wasm32-unknown-unknown graph that contains `rsa` is never compiled by CI.

**E8 — RSA key material and its usage in the repo (re-scoped, examples not inventory, per
expert fixes).** The repo DOES contain RSA key material, and the PKCS#8 fixtures are actively
used for private-key operations — in tests:

- PKCS#8 `BEGIN PRIVATE KEY` fixtures whose content is real RSA-2048 keys
  (`openssl pkey -text` confirms), e.g. `crates/camel-bundles/tests/fixtures/test_rsa_private.pem`,
  `camel-test/tests/fixtures/subst_key_a_private.pem`, `camel-cli` TLS/asset test fixtures.
- Rust test code SIGNS test JWTs (RS256) with these fixture private keys:
  `camel-auth/src/jwt.rs:276-277` (`EncodingKey::from_rsa_pem(TEST_RSA_PRIVATE_PEM)` +
  `encode`, in cfg(test)), `camel-bundles/src/security_boot.rs:1164-1165`,
  `camel-test/tests/audience_substitution_test.rs:122-123`. These are examples, not a
  repository-wide inventory.
- The Java bridge configs name checked-in placeholder TLS keys in `bridges/{cxf,jms,xml}/src/main/resources/application.yml`
  (`tls/placeholder-server.key` etc. — Quarkus TLS config, Java bridge processes, outside the
  Rust graph).

The operative, scoped claims: (a) **rust-camel does not call the affected `rsa` crate.**
Production RSA private-key operations DO exist: rustls TLS accepts operator-supplied RSA keys
(`camel-http/src/lib.rs:1676-1705` `load_tls_config`; analogous loader in camel-ws) — but that
key material goes to rustls's crypto provider (ring/aws-lc), a code path distinct from the
`rsa` crate. In Rust test code, the only RSA private-key operations run in cfg(test)/tests
processes with committed fixture keys, through jsonwebtoken's selected backend — again not the
`rsa` crate. (b) on the checked host graphs even those test signing operations never execute
`rsa`-crate code — the unified backend is `aws_lc_rs` (E5/E6), and `rsa` is absent from both
checked host graphs (E1/E2). Zero PKCS#1 `RSA PRIVATE KEY` markers exist, but PKCS#8 can wrap
RSA keys (these do), so marker absence alone proves nothing.

**E9 — lock state:** `jsonwebtoken 11.1.0`, `rsa 0.9.10` (single `rsa` entry).

**E10 — docs disposition:** a repo-wide grep of `docs/` (`--include="*.md"`) for
`Marvin|RUSTSEC-2023-0071|surrealdb-core 3.2.4|jsonwebtoken 10` finds no document stating the old
chain — the stale text lives only in `.cargo/audit.toml`. No doc edits in this change.

## Probe — SurrealDB connection modes (source read, e_opus ruling Q2, 2026-12-18)

Source read of `crates/components/camel-component-surrealdb/src/pool_factory.rs`, verified in
this worktree. No runnable test: the probe is a source reading only (ruling Q2).

- **Embedded `mem://`** (`pool_factory.rs:219-225`): each connect spawns a fresh embedded
  instance with **authentication disabled** — there is no root user, and the signin step is
  skipped. No token is issued or verified by rust-camel's use of this mode.
- **Remote** (`pool_factory.rs:327-336`): remote endpoints (`ws`/`wss`/`http`/`https`) call
  `signin(Root { username, password })` — a username/password exchange. That proves the
  component supplies credentials; it does NOT prove JWT handling stays on the server: per the
  e_gpt fresh-bless source read, SurrealDB 4.1.0 returns an access token after root sign-in
  (`surrealdb src/iam/signin.rs:646-687`) and its HTTP SDK can store and resend that token as
  bearer auth (`src/engine/remote/http/mod.rs:1071-1087,498-519`). The inspected client paths
  carry the token without RSA signing or verification. This source read makes no claim about
  how the remote server handles the token.
- **No rust-camel code path signs or verifies RSA JWTs through the `rsa` crate.** camel-auth's
  RS256 goes through jsonwebtoken's `aws_lc_rs` CryptoProvider (E5/E6).
- **Explicitly out of scope:** what an embedded SurrealDB engine would do on wasm32 if an
  operator defined an RS256 `ACCESS`. rust-camel ships no such configuration, and the rationale
  does not depend on it. No claim about SurrealDB server internals is made here or in the
  audit.toml text.

## Non-reachability argument (what the new audit.toml block states)

Scoped to the checked graphs (expert fix 2 — no universal claim):

1. The checked host graphs — locked, default and `--all-features` — contain zero `rsa` (E1/E2).
2. The checked wasm32 graph resolves `rsa 0.9.10`, entering through jsonwebtoken 11.1.0's
   `rust_crypto` feature enabled by surrealdb-core and surrealdb-expr 4.1.0 on
   `cfg(target_family = "wasm")` (E3/E3d/E4).
3. In that wasm graph both crypto backends unify, and jsonwebtoken 11.1.0 auto-selects neither
   `CryptoProvider` (E6); explicit `install_default()` remains possible, so this is a claim about
   automatic selection in the checked graphs, not a proof of universal non-reachability.
4. CI never compiles the workspace wasm32 graph — it builds only detached guest crates that do
   not pull jsonwebtoken (E7). This is release-surface scoping, not a wasm-buildability claim.
5. The Marvin vector needs RSA private-key operations observable over a network timing channel
   in production **through the affected `rsa` crate**. rust-camel does not call `rsa`-crate
   private-key operations. Three flows must be kept distinct: (i) camel-auth's own
   `JwtValidator`/`JwksProvider` verifies with public material (remote JWKS); (ii) the
   SurrealDB component signs in with `signin(Root{username,password})` on remote endpoints and
   skips signin on embedded `mem://` (authentication disabled) — probe section above; the SDK
   may store and resend a server-issued access token as bearer auth (opaque carriage); the
   source read shows no client-side RSA signing or verification, and no claim about SurrealDB
   server behaviour is made; (iii) production rustls TLS accepts operator-supplied RSA keys
   (`camel-http/src/lib.rs:1676-1705`), but that material feeds rustls's crypto provider, not
   the `rsa` crate. The repo's RSA key material includes, non-exhaustively (E8): PKCS#8
   fixtures used for test JWT signing under cfg(test)/tests, and JMS/CXF/XML `application.yml`
   placeholders — none of it is passed to the `rsa` crate. On the checked host graphs the
   `rsa` crate is absent (E1/E2); in the checked wasm32 graph it resolves (E3) but is
   auto-selected by no `CryptoProvider` (E6).

## Affected crates

None (no source change). File touched: `.cargo/audit.toml`. Architectural boundary: none —
build/audit configuration only.

## Removal analysis (no dependency bump in this change)

- `jsonwebtoken 12.0.0` moved to `rsa ^0.10` (the advisory's first-patched line), so a workspace
  bump 11 -> 12 would take camel-auth/bundles/test off the affected `rsa` line for their own node.
- **The lock entry does not clear from a workspace bump alone.** BOTH `surrealdb-core` AND
  `surrealdb-expr` 4.1.0 pin `jsonwebtoken 11.1.0` (both target stanzas, E4); with the workspace
  on 12, the lock would carry two jsonwebtoken majors, and the wasm32 unification of the
  SurrealDB crates' `jsonwebtoken 11 + rust_crypto` would still keep `rsa 0.9.10` in the wasm
  graph. 4.1.0 is the latest surrealdb line, so no upgrade removes the pins today.
- **Lock-clearing trigger (expert fix 4, refined by fresh-bless finding 3): every affected
  path must clear.** That means BOTH surrealdb-core AND surrealdb-expr stop pinning
  `jsonwebtoken 11`/`rust_crypto` on wasm (upstream watch), or drop the wasm-specific backend
  selection — clearing only one leaves the other's path intact. Concrete check: an empty
  UNVERSIONED inverse tree (`cargo tree -i rsa --workspace --target wasm32-unknown-unknown`
  printing nothing, exit 0) is NOT sufficient evidence — it cannot distinguish an affected
  `rsa` 0.9.x release from a patched one. Check the affected line by versioned package ID:
  `cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown` fails with
  "did not match any packages" (exit 101, verified in-worktree with `rsa@9.9.9` as the absent
  probe) once the affected release is gone from the wasm32 graph — which requires BOTH
  surrealdb-core and surrealdb-expr off jsonwebtoken `rust_crypto`. Exit 101 checks only
  `rsa@0.9.10` — it does not rule out another affected version in `Cargo.lock` (the advisory's
  patched line is >= 0.10.0, so any 0.9.x release is affected). Before removing the ignore,
  also confirm that `Cargo.lock` contains no `rsa` version affected by RUSTSEC-2023-0071.
- **If the workspace later bumps jsonwebtoken 11 -> 12, API compat to check** (camel-auth,
  camel-bundles, camel-test): the `encode`/`decode` surface (`EncodingKey`, `DecodingKey`,
  `Validation`, `Algorithm`, `Header`), JWK/JWKS types used by keycloak/token flows, the
  `aws_lc_rs` feature name continuing to exist in 12, and any error-type changes
  (`ErrorKind`) consumed in match arms.
- **CI closure-assertion idea (follow-up only, no lint machinery here):** a lightweight check
  that host-target trees never contain `rsa` — e.g. `cargo tree -i rsa --workspace
  --all-features` failing the build if non-empty — would convert this rationale from a
  periodically-stale comment into an enforced invariant.

bd follow-up: filed in task 2 (tracks the jsonwebtoken 12 evaluation + surrealdb pin watch).

## Risks / trade-offs

- Rationale text only; the `ignore` array is untouched, so no advisory changes from ignore to
  fail mode. `cargo audit` is run as acceptance (task 1) and the gates sweep re-runs it if
  enabled locally.
- The comment must not over-claim: it states graph facts (E1-E7) and repo facts (E8), not a
  general "rsa is safe" claim.
