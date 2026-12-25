# Design: wasm32-kernel-check

Base: `dcee64e5d` (`v0.75.0`, `origin/main`). Worktree:
`/home/shared/rust-camel-worktrees/wasm32-kernel-check` (branch
`feature/wasm32-kernel-check`). Probe tree:
`/home/shared/rust-camel-worktrees-probes/a4/tree` (throwaway copy, not
committed). Toolchain for wasm work: `rustc 1.101.0` / `cargo 1.101.0` from
`/nix/store/vjffq83qbby09mnkcnvwmxs7m07dp2qh-rust-minimal-1.101.0/bin`
(the host rustup toolchain lacks `wasm32-unknown-unknown`).

Probe method: the probe tree is this worktree's files copied outside the repo.
Only the target-gated `camel-auth` dependency block was applied for the
security graph measurements; the native tests below temporarily selected
`rust_crypto` in the native table and added a throwaway
`tests/alg_rejection_probe.rs`. None of those probe edits are committed.
The permanent change adds permanent rejection tests and only the target-gated
manifest tables.

## 1. Gate decision

**Chosen camel-auth gate:
`cfg(all(target_arch = "wasm32", target_os = "unknown"))`.**

- `wasm32-unknown-unknown` only: `jsonwebtoken = { version = "11",
  default-features = false, features = ["rust_crypto", "use_pem"] }` plus
  `getrandom02 = { package = "getrandom", version = "0.2", features = ["js"] }`.
- Everything else (`not(all(target_arch = "wasm32", target_os = "unknown"))`,
  including native and `wasm32-wasip2`/`wasm32-wasip1`) keeps
  `jsonwebtoken.workspace = true` (`aws_lc_rs`).
- Rationale: matches the existing clock/entropy predicate in
  `crates/camel-api/Cargo.toml:47` and `crates/camel-api/src/clock.rs`.
  p3's `cfg(target_arch = "wasm32")` also selects the pure-Rust backend and the
  `getrandom 0.2` `js` feature on WASI, where `js` is a no-op and the
  `rust_crypto` backend is UNVERIFIED. The ticket requires not extending the
  gate to WASI without a check; WASI stays on the native branch and is not
  checked or claimed beyond `cargo check -p camel-api --target wasm32-wasip2`.
- For camel-auth's own native package graph (no other crate enabling
  `jsonwebtoken/rust_crypto`), the closure is unchanged: same `jsonwebtoken`
  workspace dependency (`aws_lc_rs`, `default`, `use_pem`), no new crate.
- **Target tables are not backend exclusivity.** These are per-dependency
  declarations; Cargo feature unification is graph-wide. Any graph that also
  enables `jsonwebtoken/rust_crypto` (including a native graph, e.g. a
  workspace/`--all-features` build or a consumer adding the feature) unifies
  both `rust_crypto` and `aws_lc_rs` on the single `jsonwebtoken` node.
  `jsonwebtoken 11.1.0` then auto-selects neither CryptoProvider
  (`src/crypto/mod.rs:93-129`) and its fallback provider panics at first
  signer/verifier use unless `CryptoProvider::install_default` is called.
  The gate therefore guarantees camel-auth's declared dependency on
  `wasm32-unknown-unknown` and the native closure in its own graph, not
  process-wide provider exclusivity; the auth guarantees below rest on the
  algorithm pin and public-key handling, not on provider exclusivity.

**Same predicate for the other target gates:**

- `camel-component-api`: base `tokio` drops `net`; a
  `cfg(not(all(target_arch = "wasm32", target_os = "unknown")))` table adds
  `tokio` feature `net`.
- `camel-core`: base `tokio` drops `fs`; a
  `cfg(not(all(target_arch = "wasm32", target_os = "unknown")))` table adds
  `tokio` feature `fs`; `pub mod disk_offload` and
  `pub use disk_offload::DiskPayloadStore` in
  `crates/camel-core/src/cache/mod.rs` get the same
  `#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]`.
- Rationale: this is the clock/entropy predicate, not
  `target_family = "wasm"`; it avoids changing unverified WASI behaviour while
  removing the native-only tokio features from the checked unknown target.
  Phase 4 measured the same shims with `not(target_family = "wasm")` on
  `wasm32-unknown-unknown`; the narrower predicate keeps native identical and
  leaves WASI as on main. WASI tokio behaviour is UNVERIFIED.

## 2. Manifest, lockfile, docs and CI plan

1. `crates/services/camel-auth/Cargo.toml`: remove the top-level
   `jsonwebtoken.workspace = true`; add the two target tables above with a
   comment stating the WASI exclusion/unverified status.
2. `crates/components/camel-component-api/Cargo.toml`: move `net` from the
   base `tokio` feature list into the target table.
3. `crates/camel-core/Cargo.toml` + `src/cache/mod.rs`: move `fs` to the
   target table and gate `disk_offload`/`DiskPayloadStore` with the same
   predicate.
4. Lockfile:
   - `camel-auth` gains a `getrandom 0.2.17` dependency edge (target-gated;
     the package is already in main's lock).
   - `cargo update -p ahash --offline` (run in probe tree with the new
     manifest; output below) records the native edge diff:
     ```
     Locking 0 packages to highest compatible versions
     --- before
     +++ after
     @@ ahash 0.8.17 dependencies
     -  "getrandom 0.3.4",
        "getrandom 0.4.4",
     @@ tempfile 3.27.0 dependencies
     -  "getrandom 0.3.4",
     +  "getrandom 0.4.4",
     ```
     No package is added or removed; `ahash` and `tempfile` move
     `getrandom 0.3.4 -> 0.4.4` (ahash drops the 0.3.4 edge). Other crates in
     the lock still reference `getrandom 0.3.4`, so that package remains.
     Native package+feature set is unchanged; `camel-cli` default and
     `flavor-regular,exec` closures are unchanged (golden fixtures untouched).
5. Documented check in `CONTRIBUTING.md` as experimental compile-only
   evidence, no support claim, each crate checked by itself:
   ```sh
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-api --target wasm32-unknown-unknown
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-processor --target wasm32-unknown-unknown
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-core --target wasm32-unknown-unknown
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-dsl --target wasm32-unknown-unknown
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-builder --target wasm32-unknown-unknown
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-auth --no-default-features --target wasm32-unknown-unknown
   RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo check -p camel-component-api --no-default-features --target wasm32-unknown-unknown
   cargo check -p camel-api --target wasm32-wasip2
   ```
   `camel-auth` and `camel-component-api` use `--no-default-features`:
   their defaults (`remote`, `tls`) pull reqwest/tokio-net and
   rustls/aws-lc-sys respectively. The wasip2 command deliberately runs
   without the `RUSTFLAGS` cfg.
6. CI: add a compile-only job `wasm32-kernel-check` in
   `.github/workflows/ci.yml` with
   `dtolnay/rust-toolchain` stable targets `wasm32-unknown-unknown` and
   `wasm32-wasip2`, running the exact documented commands above (per-command
   `RUSTFLAGS`, not exported into the wasip2 command). No runtime tests, no
   support claim. Workflow edits remain subject to human ownership.
7. Verification commands (implementation gate):
   each crate by itself; `camel-auth` and `camel-component-api` COMPONENT
   LANE rows; **all three unconditional `camel-core` COMPONENT LANE rows**
   from `AGENTS.md`:
   `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
   `cargo test -p camel-core --lib --features test-support`, and
   `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`;
   `cargo xtask lint-publish-registration`, `lint-publish-cycles`,
   `lint-component-deps`; `cargo audit`; native camel-auth closure diff;
   `camel-cli` feature-profile golden tests. Full wasm32 `cargo check` on the
   integrated main tree was **not run in this proposal stage** (Phase 4
   measured it on v0.74.0); the implementation runs the exact command set
   above and records the results.

## 3. Security evaluation (a)-(d)

### (a) Dependency graph measurements (wasm32 path)

All commands run in the probe tree on the base tree with the target-gated
`camel-auth` block applied (`jsonwebtoken` 11.1.0 `rust_crypto` on
`all(target_arch = "wasm32", target_os = "unknown")`). Output is verbatim
except omitted rustc/package-cache lock lines.

```
$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i rsa
rsa v0.9.10
└── jsonwebtoken v11.1.0
    └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)

$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i crypto-bigint
crypto-bigint v0.5.5
└── elliptic-curve v0.13.8
    ├── ecdsa v0.16.9
    │   ├── p256 v0.13.2
    │   │   └── jsonwebtoken v11.1.0
    │   │       └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)
    │   └── p384 v0.13.1
    │       └── jsonwebtoken v11.1.0 (*)
    ├── p256 v0.13.2 (*)
    ├── p384 v0.13.1 (*)
    └── primeorder v0.13.6
        ├── p256 v0.13.2 (*)
        └── p384 v0.13.1 (*)

$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i curve25519-dalek
curve25519-dalek v4.1.3
└── ed25519-dalek v2.2.0
    └── jsonwebtoken v11.1.0
        └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)

$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i smartstring
error: package ID specification `smartstring` did not match any packages

$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i libsqlite3-sys
error: package ID specification `libsqlite3-sys` did not match any packages
```

Backend feature trees (same probe tree):

```
$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e features -i jsonwebtoken
jsonwebtoken v11.1.0
├── jsonwebtoken feature "rust_crypto"
│   └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)
└── jsonwebtoken feature "use_pem"
    └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)

$ cargo tree -p camel-auth --no-default-features -e features -i jsonwebtoken
jsonwebtoken v11.1.0
├── jsonwebtoken feature "aws_lc_rs"
│   └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)
├── jsonwebtoken feature "default"
│   └── camel-auth v0.75.0 (/home/shared/rust-camel-worktrees-probes/a4/tree/crates/services/camel-auth)
└── jsonwebtoken feature "use_pem"
    └── jsonwebtoken feature "default" (*)

$ cargo tree -p camel-auth --no-default-features --target wasm32-wasip2 -e features -i jsonwebtoken
jsonwebtoken v11.1.0
├── jsonwebtoken feature "aws_lc_rs"   (same native output; WASI not switched)

$ cargo tree -p camel-auth --no-default-features --target wasm32-unknown-unknown -e normal -i aws-lc-sys
warning: nothing to print.
```

Per-crate kernel wasm32 check (same `-e normal -i` form, `--no-default-features`
for `camel-auth` and `camel-component-api`):

| crate checked | rsa | crypto-bigint | curve25519-dalek | smartstring | libsqlite3-sys |
|---|---|---|---|---|---|
| `camel-api` | absent (101) | absent (101) | absent (101) | absent (101) | absent (101) |
| `camel-processor` | present | present | present | absent | absent |
| `camel-core` | present | present | present | absent | absent |
| `camel-dsl` | present | present | present | absent | absent |
| `camel-builder` | present | present | present | absent | absent |
| `camel-auth --no-default-features` | present | present | present | absent (101) | absent (101) |
| `camel-component-api --no-default-features` | present | present | present | absent (101) | absent (101) |

When six kernel crates pull `camel-auth`, each reaches the three crates only
through `camel-auth` -> `jsonwebtoken 11.1.0` (`rust_crypto`) on this target.
Whole-workspace wasm32 graph (`cargo tree --workspace --target
wasm32-unknown-unknown -e normal -i ...`) still has both `camel-auth` and
`surrealdb-core`/`surrealdb-expr 4.1.0` paths to `jsonwebtoken 11.1.0` for
`rsa`, `crypto-bigint` and `curve25519-dalek`; it also still reaches
`smartstring 1.0.1` via `rhai`/`camel-language-rhai` and `libsqlite3-sys
0.30.1` via `sqlx`/`camel-component-sql`. The kernel check is per-crate
(`-p`), so those two are outside its graph.

**Note on feature unification (graph-scoped):** target tables do not make
backend selection exclusive. With `--workspace` on wasm32 (or any native graph
enabling `jsonwebtoken/rust_crypto`) both `aws_lc_rs` and `rust_crypto` are
unified on the same `jsonwebtoken` node; jsonwebtoken then auto-selects
neither provider and panics at first verify unless
`CryptoProvider::install_default` is called
(`jsonwebtoken-11.1.0/src/crypto/mod.rs:93-129`). The documented wasm32 check
uses individual `-p` commands, where `camel-auth`'s graph has exactly
`rust_crypto`; this is why the CI step must not use `--workspace`. The
security statements below are scoped to the graph where camel-auth's
target-gated `rust_crypto` is the enabled jsonwebtoken backend; the code-path
and key-operation findings do not depend on that exclusivity.

### (b) Camel-auth code paths and key operations

Production (non-test) `camel-auth` code reaches `jsonwebtoken` only through
`LocalJwtValidator` (`crates/services/camel-auth/src/jwt.rs:29`, exported from
`lib.rs`):

- `jwk_to_decoding_key` (`jwt.rs:56-64`) constructs
  `DecodingKey::from_rsa_pem(n.as_bytes())` or
  `DecodingKey::from_rsa_components(n, e)` — both RSA **public** key forms;
  the JWKS model `Jwk { n, e }` carries public components.
- `key_matches` (`jwt.rs:75-79`) accepts a JWK only when `kid` matches and
  `alg` is absent or exactly `"RS256"` and `use` is absent or `"sig"`.
- `validate_signature` (`jwt.rs:103-148`) calls `decode_header`, fetches the
  matching JWK, builds the decoding key, creates
  `Validation::new(Algorithm::RS256)` with `validate_aud = false`, and calls
  `decode::<serde_json::Value>`. `ExpiredSignature` maps to
  `AuthError::TokenExpired`; other decode errors map to `TokenInvalid`.
- `validate` (`jwt.rs:82-101`) enforces constructor-configured audience and
  issuer fail-closed (empty set rejects), in addition to expiry validation
  inside `decode`. `TokenAuthenticator` (`token_authenticator.rs:42-79`)
  delegates to it or, for request-scoped constraints, calls
  `validate_signature` then enforces request issuer/audience sets.
- `oauth2.rs` has no `jsonwebtoken`/`EncodingKey`/`DecodingKey` use:
  `ClientCredentialsProvider` posts `client_id`/`client_secret` form fields to
  the token endpoint (`oauth2.rs`), no JWT client assertion or signing.
- `introspection.rs` posts `token`/`client_id`/`client_secret` to the
  introspection endpoint; `introspection_auth.rs` reads JSON claims, checks
  `active`, `exp`, `nbf`, issuer and audience, then maps claims; no JWT
  signing or verification.
- `jwks.rs` fetches/caches public JWKS (`Jwk` `n`/`e` fields) over the remote
  feature; `authn_cache.rs`/`permission_cache.rs` hash tokens/requests as
  cache keys (`hex::encode`), not cryptographic signing.
- `EncodingKey` and `encode` occur only in `#[cfg(test)]` modules:
  `jwt.rs:156,276`, `token_authenticator.rs:267-270`, and
  `authn_cache.rs:358-361`. There is no `client_assertion` or other
  production signing path in `camel-auth`.

Inside `jsonwebtoken 11.1.0` on the `rust_crypto` path:

- `decode` (`src/decoding.rs`) first checks
  `validation.algorithms.contains(&header.alg)` and returns
  `ErrorKind::InvalidAlgorithm` when the token header is not RS256, **before**
  calling `verifier_factory`/selecting a crypto backend. `verify_signature`
  repeats the family/algorithm check.
- `crypto/rust_crypto/mod.rs:115-126` maps only `Algorithm::RS256` to
  `Rsa256Verifier` for camel-auth's key/value; `Rsa256Verifier::new` rejects
  non-RSA key families.
- `crypto/rust_crypto/rsa.rs:44-66` `verify_rsa` parses
  `RsaPublicKey::from_pkcs1_der` or `RsaPublicKey::new(BigUint n, BigUint e)`
  and calls `RsaPublicKey::verify`; for RS256 this is
  `Pkcs1v15Sign::new::<Sha256>()`.
- `rsa 0.9.10` `pkcs1v15.rs:119-133,205-219` verification computes
  `rsa_encrypt(pub_key, sig)` = `alg/rsa.rs:21-23` `m.modpow(key.e(), key.n())`
  — public-key exponentiation only. The private-key paths (`RsaPrivateKey`,
  `try_sign_rsa`, `rsa_decrypt`, CRT `d`/`dp`/`dq`) are never called by
  camel-auth production code; `try_sign_rsa` is reachable only from
  `EncodingKey`/`encode`, which only tests use.

Advisory-to-code mapping:

| advisory crate | wasm32 path from camel-auth | code/operation reachable in camel-auth production | why advisory vector has no secret |
|---|---|---|---|
| `rsa 0.9.10` (RUSTSEC-2023-0071, Marvin) | `jsonwebtoken/rust_crypto -> rsa` | RS256 verification: `DecodingKey::from_rsa_*`, `Validation::new(RS256)`, `decode`; `Pkcs1v15Sign` public verify `modpow(e, n)` | only public `(n, e)` verification; no private key or private-key decryption/signing reachable; `EncodingKey` is test-only |
| `crypto-bigint 0.5.5` (RUSTSEC-2026-0387, P-384 timing) | `jsonwebtoken/rust_crypto -> p384/p256 -> ecdsa/primeorder -> elliptic-curve -> crypto-bigint` | none on any token: `decode` rejects non-RS256 before verifier factory; `DecodingKey` is RSA family; no ES256/ES384/P-384 key material | no P-384 private scalar/signing or ECDSA operation reachable |
| `curve25519-dalek 4.1.3` (RUSTSEC-2026-0620, AVX-512) | `jsonwebtoken/rust_crypto -> ed25519-dalek 2.2.0 -> curve25519-dalek` | none on any token: algorithm pin rejects EdDSA before verifier factory; no Ed25519 key material | AVX-512 backend cannot be selected on wasm32/stable and workspace sets no such flags/cfg; EdDSA unreachable |

**Evaluation verdict: guarantees hold; escalation rule not triggered.**
The two timing advisories' vectors require private-key/private-scalar
operations that camel-auth production does not perform on any target, and
the AVX-512 advisory requires a backend selection impossible on the checked
target and not enabled in this repo. These findings are about camel-auth's
source paths and companion key operations; they hold on any graph on which
verification reaches jsonwebtoken, and do not rely on the target tables
making the crypto provider globally exclusive (if a graph unifies
`rust_crypto` with `aws_lc_rs`, explicit `CryptoProvider::install_default` is
needed first). SurrealDB's existing separate exposure rationale is retained.
(One nuance recorded as fact: jsonwebtoken's PEM decoder understands
private-key PEM tags, but `camel-auth` feeds it public JWK/PEM material and
the RS256 verification path only uses the RSA public key; no private
operation is reachable.)

### (c) Guarantee preservation tests

Probe native build selecting `rust_crypto` (temporary native table override
in the probe tree, no commit): the existing camel-auth unit/contract suite
was run with the pure-Rust backend:

```
$ cargo test -p camel-auth --lib -- --test-threads=2
...
test result: ok. 227 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.01s
```

This includes existing `jwt::tests` for valid RS256, expired token, wrong
audience, wrong issuer, missing `sub`, key alg/use mismatch, and
`token_authenticator::tests` for audience/issuer request-scoped enforcement,
plus authn-cache/permission/oauth2/introspection suites (the native build
used the same `rust_crypto` backend, no `aws_lc_rs` edge in that probe).
**Algorithm-pin rejection must assert the reason, not just the variant.**
The first throwaway probe only matched `AuthError::TokenInvalid(_)` for
ES256/ES384/EdDSA tokens carrying bogus signatures. That is insufficient: if
an algorithm were added to the allowlist, the RSA decoding key would fail
later with a key-family error, which is also `TokenInvalid(_)`. The probe
was replaced with an exact-reason test (`alg_exact_probe`, not committed) and
an error-printing probe (`alg_error_probe`).

Observed baseline on the probe's native `rust_crypto` build:

```
$ cargo test -p camel-auth --test alg_exact_probe
running 2 tests
test none_rejected_by_header_parser ... ok
test non_rs256_alg_rejected_by_alg_check_not_later ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
```

Exact `camel-auth` errors are:

- HS256/384/512, PS256/384/512, RS384/512, ES256/384 and EdDSA (with valid
  HMAC/RSA-signed or header-only tokens and an RSA public JWKS key):
  `AuthError::TokenInvalid("InvalidAlgorithm")`.
- `none`: `AuthError::TokenInvalid("invalid JWT header: JSON error: unknown variant `none`, expected one of `HS256`, ...")` — rejected by the JWT header parser, not the algorithm allowlist, so it is a separate header case.

The `alg_error_probe` output for the same matrix confirmed
`TokenInvalid("InvalidAlgorithm")` for every alg-allowlist case and the
header-parser error for `none`.

**Probe counterfactual (temporarily broadening the allowlist).** In the
probe copy of `crates/services/camel-auth/src/jwt.rs`,
`validation.algorithms` was temporarily set to all 12 jsonwebtoken
algorithms and the probe tests were rerun (file restored afterwards):

```
$ cargo test -p camel-auth --test alg_exact_probe
running 2 tests
test none_rejected_by_header_parser ... ok
test non_rs256_alg_rejected_by_alg_check_not_later ... FAILED
assertion `left == right` failed: HS256: wrong rejection reason
  left: "InvalidKeyFormat"
 right: "InvalidAlgorithm"
test result: FAILED. 1 passed; 1 failed
```

With the broadened allowlist the bogus-signature cases stop failing at the
algorithm gate and fail later: HS256/384/512, ES256/ES384 and EdDSA return
`TokenInvalid("InvalidKeyFormat")` (key-family check), while PS*/RS384/512
still hit `verify_signature_body`'s mixed-family rejection in that synthetic
all-algorithms validation. The prior weak `matches!(TokenInvalid(_))`
assertion therefore accepts those tokens even after the pin is weakened;
the exact-message assertion fails. `none` stays a header-parse rejection and
is tested separately, so its assertion does not depend on the allowlist.

**Permanent test mechanism.** With the existing error type
(`AuthError::TokenInvalid(String)` populated by `e.to_string()` in
`jwt.rs:139-142`), the minimal distinguishing mechanism is to assert the
exact message `"InvalidAlgorithm"` for the alg-allowlist matrix (HS256/384/
512, PS256/384/512, RS384/512, ES256/ES384, EdDSA) and a separate assertion
for the `none` header error (`starts_with("invalid JWT header:")`), plus the
valid RS256 public-key acceptance and audience/issuer/expiry checks. If
jsonwebtoken's Display text changes, the test fails loudly rather than
silently weakening; no public API change is needed. A stronger
version-independent alternative (not required for this change) would be to
map `jsonwebtoken::errors::ErrorKind::InvalidAlgorithm` to a dedicated
stable marker/string in `jwt.rs` before the test compares it.

Permanent test names: add **`rejects_non_rs256_at_algorithm_gate`** (the
alg-allowlist matrix asserting the exact `AuthError::TokenInvalid("InvalidAlgorithm")`
message for HS256/384/512, PS256/384/512, RS384/512, ES256/ES384, EdDSA)
and **`rejects_none_at_header_parser`** (the separate `"none"` header case
asserting `TokenInvalid` with a message starting `"invalid JWT header:"`) to
camel-auth's test surface, alongside the valid RS256 public-key baseline.
The existing per-guarantee tests/modules are retained and named:

- **Audience:** `jwt::tests::rejects_wrong_audience`;
  `token_authenticator::tests::audience_mismatch_rejects`,
  `empty_constructor_audience_fails_closed`,
  `empty_constructor_audience_replaced_by_request_audiences`,
  `request_audience_overrides_constructor_default`.
- **Issuer:** `token_authenticator::tests::issuer_not_accepted_rejects`,
  `empty_constructor_issuer_fails_closed`, `empty_issuers_accepts_any`
  (constructor/request-scoped issuer enforcement; no separate
  `jwt::tests` wrong-issuer test exists on main).
- **Expiry:** `jwt::tests::rejects_expired_token`,
  `token_authenticator::tests::test_authenticate_bearer_token_expired`,
  `authn_cache::tests::expired_token_not_served_from_cache`,
  `introspection_auth::tests::introspection_rejects_expired_token`,
  `introspection_auth::tests::introspection_rejects_not_yet_valid_token`.
- **Public-only key handling:** `jwt::tests::validator` + `MockJwks` feed
  `TEST_RSA_PUBLIC_PEM` (never the private fixture) into the validator;
  `jwt::tests::validates_valid_token`,
  `rejects_key_with_alg_mismatch`, `rejects_key_with_use_mismatch`,
  `accepts_key_without_alg_or_use`, and the remote JWKS tests
  (`validate_signature_concurrent_unknown_kids_bounded`,
  `rotated_key_recovery_after_cooldown`) use the public PEM-in-`n` JWKS
  fixture; `EncodingKey` appears only in `jwt::tests`,
  `token_authenticator::tests`, and `authn_cache::tests`.

These permanent tests run in the normal native lane under `aws_lc_rs`, and
the same suite is repeated with the probe native-table override to evidence
the `rust_crypto` backend (the method above). No production guarantee is
changed. `audience-enforcement` spec semantics are unchanged and its
provider audience/cache tests are in the 227-test suite.

### (d) `.cargo/audit.toml` exceptions

Keep the exceptions; rewrite the three affected entries truthfully with the
wasm32-specific reachability and the measured chain/versions, retaining the
SurrealDB rationale:

- **RUSTSEC-2023-0071 (`rsa 0.9.10`)**: document that camel-auth's
  wasm32-unknown-unknown graph reaches `rsa` via `jsonwebtoken 11.1.0`
  `rust_crypto` (the old "never reaches" sentence was false), with the
  `cargo tree -i rsa` output and the public-key RS256 verification finding
  from (a)-(b). Keep the SurrealDB paragraph. Removal condition now requires
  BOTH SurrealDB's wasm jsonwebtoken/rust_crypto pin to stop AND camel-auth's
  wasm32 backend to stop pulling `rsa` (backend removed or jsonwebtoken drops
  `rsa` from `rust_crypto`); verify with
  `cargo tree -i rsa@0.9.10 --workspace --target wasm32-unknown-unknown`
  failing with no match, and confirm `Cargo.lock` has no affected `rsa`.
- **RUSTSEC-2026-0387 (`crypto-bigint 0.5.5`)**: update the chain to the
  measured lock (`jsonwebtoken 11.1.0 -> p256 0.13.2 / p384 0.13.1 ->
  ecdsa 0.16.9 / primeorder 0.13.6 -> elliptic-curve 0.13.8 -> crypto-bigint
  0.5.5`) and state both reachability sources (`camel-auth` wasm32
  `rust_crypto` graph and `surrealdb-core`/`surrealdb-expr 4.1.0`). Record that
  camel-auth pins RS256 so the ES/P-384 path is rejected before backend
  selection and no P-384 private scalar/signing exists; retain the SurrealDB
  rationale and upgrade-path note. Removal condition: both chains no longer
  reach `crypto-bigint 0.5.5` / reach `>= 0.7.6`, verified by
  `cargo tree -i crypto-bigint@0.5.5 --workspace --target wasm32-unknown-unknown`
  no match.
- **RUSTSEC-2026-0620 (`curve25519-dalek 4.1.3`)**: record the new
  camel-auth wasm32 graph reachability (`jsonwebtoken 11.1.0 ->
  ed25519-dalek 2.2.0 -> curve25519-dalek 4.1.3`) alongside the SurrealDB
  chain (update the stale `jsonwebtoken 10.4.0` reference to the measured
  11.1.0), and that camel-auth rejects EdDSA via RS256 pin, has no Ed25519
  key material, and the advisory requires an AVX-512 backend selection
  impossible on wasm32 / not set in this repo (stable toolchain, no RUSTFLAGS
  or target-cpu). Removal condition: neither SurrealDB nor camel-auth's
  wasm32 backend reaches `curve25519-dalek 4.x` (e.g. ed25519-dalek/curve
  upgrade or backend removal), verified with the versioned
  `cargo tree -i curve25519-dalek@4.1.3 --workspace --target wasm32-unknown-unknown`
  check.
- **Graph-scoped wording for all rewritten entries.** The audit text SHALL
  say that `camel-auth`'s target-gated `rust_crypto` declaration is what adds
  the wasm32 reachability, and SHALL NOT claim the target tables make backend
  selection exclusive: a graph (native or wasm32) that also enables
  `jsonwebtoken/rust_crypto` unifies both features on the jsonwebtoken node
  and needs an explicit `CryptoProvider::install_default` before
  verification. The justification rests on camel-auth's RS256 pin and
  public-key-only operations, which hold whether or not a provider is
  installed explicitly.
- **RUSTSEC-2026-0249 (`smartstring`) and RUSTSEC-2026-0459
  (`libsqlite3-sys`)**: not reached by any kernel wasm32 crate graph (table
  in (a)); they remain reachable only through unrelated whole-workspace
  crates (`rhai`, `sqlx`). Their existing justifications and removal
  conditions stand unchanged; they do not depend on camel-auth's wasm32
  backend.

Baseline `cargo audit` on main with the current ignore list exits 0 (0
vulnerabilities; allowed unmaintained warnings only); the rewrite must keep
`cargo audit` passing. If implementation finds a private-key/private-scalar
operation reachable, cannot preserve the algorithm pin or audience/issuer/
expiry guarantees, or cannot state an exception truthfully, it must STOP and
open a human ticket with the options in the bd ticket (verification-only
failing-closed backend, camel-auth native-only, or drop the wasm32 backend);
no waiver or exception widening.

## 4. Alternatives considered

- **`cfg(target_arch = "wasm32")` backend gate (p3)**: rejected — selects
  `rust_crypto` and the `getrandom 0.2` `js` feature on WASI where they are
  unverified/no-op; does not match the clock/entropy predicate.
- **`target_family = "wasm"` for tokio net/fs/DiskPayloadStore (spike shim)**:
  rejected for consistency with the clock gate and to leave WASI behaviour
  unchanged; the narrower predicate produces the same native/unknown result.
- **`--workspace` wasm32 check**: rejected — workspace feature unification
  enables both jsonwebtoken crypto backends on one node (fallback provider
  panics), and it includes non-kernel crates. The documented check is per
  crate; each crate must pass by itself.
- **Split the change**: not required — the security evaluation and audit
  rationale depend on the backend gate being present, and the CI/manifest/
  lockfile edits are small enough for one change; see report for the split
  judgement.

## 5. Risks and unverified items

- **Unverified (stage)**: full seven-crate `cargo check` on the integrated
  current main was not rerun in this proposal stage; Phase 4 measured the
  shims on v0.74.0. Implementation must rerun the documented commands.
- **Unverified (WASI)**: `rust_crypto` and tokio-less WASI behaviour are not
  tested; the gate deliberately excludes WASI and no claim is made beyond
  `camel-api` wasm32-wasip2.
- **CI ownership**: the ci.yml job is specified here; workflow changes remain
  subject to human ownership and are not claimed green until CI runs.
- **Audit overlap**: the 2026-12-24 audit refresh ticket rc-z4286 touches
  `.cargo/audit.toml`; this change rewrites only the three entries reached by
  the wasm32 path and must not leave stale "camel-auth never reaches" text.
- **Feature unification**: any future `--workspace` wasm32 invocation can
  enable both jsonwebtoken backends and panic without an explicit provider;
  keep the documented checks per-crate.
- **Lockfile**: `cargo update -p ahash` must be recorded with the native edge
  diff; no new package may appear in `Cargo.lock`. `camel-cli` golden closure
  must remain byte-identical.

## 6. Affected crates and files

`crates/services/camel-auth/{Cargo.toml,src/jwt.rs tests or tests/}`,
`crates/components/camel-component-api/Cargo.toml`,
`crates/camel-core/{Cargo.toml,src/cache/mod.rs}`; checked unchanged
`camel-api`, `camel-processor`, `camel-dsl`, `camel-builder`; root
`Cargo.lock`, `.cargo/audit.toml`, `CONTRIBUTING.md`,
`.github/workflows/ci.yml`. Component lanes: `camel-auth`,
`camel-component-api`, and all three unconditional `camel-core` AGENTS.md
rows: `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
`cargo test -p camel-core --lib --features test-support`, and
`cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`.
