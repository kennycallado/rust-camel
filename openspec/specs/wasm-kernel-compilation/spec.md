# wasm-kernel-compilation Specification

## Purpose
TBD - created by archiving change wasm32-kernel-check. Update Purpose after archive.
## Requirements
### Requirement: Documented kernel wasm32 compilation check

The repository SHALL document an experimental compile-only kernel check in its
contributor docs. The check SHALL compile each kernel crate by itself for
`wasm32-unknown-unknown` with
`RUSTFLAGS='--cfg getrandom_backend="wasm_js"'`: `camel-api`,
`camel-processor`, `camel-core`, `camel-dsl`, `camel-builder`, `camel-auth`
with `--no-default-features`, and `camel-component-api` with
`--no-default-features`. The check SHALL also compile `camel-api` for
`wasm32-wasip2`. The documentation SHALL state that the result is
experimental compile-only portability evidence and makes no supported-platform
claim.

#### Scenario: each kernel crate passes its own wasm32 check

- **GIVEN** the documented kernel check commands on a clean checkout
- **WHEN** each `cargo check -p <crate> ... --target wasm32-unknown-unknown` command runs individually
- **THEN** every one of the seven commands exits 0, with `--no-default-features` on `camel-auth` and `camel-component-api`

#### Scenario: camel-api passes on wasm32-wasip2

- **GIVEN** the documented WASI check command
- **WHEN** `cargo check -p camel-api --target wasm32-wasip2` runs without the wasm-js RUSTFLAGS cfg
- **THEN** the command exits 0

#### Scenario: docs separate evidence from support

- **GIVEN** the contributor documentation section for the kernel check
- **WHEN** a contributor reads it
- **THEN** it names the exact commands, targets and feature flags and states that this is compile-only experimental evidence with no support claim

### Requirement: camel-auth wasm32 crypto backend gate

`camel-auth` SHALL select the pure-Rust `jsonwebtoken` backend only under
`cfg(all(target_arch = "wasm32", target_os = "unknown"))`, using
`jsonwebtoken` 11 with `default-features = false` and features
`rust_crypto` and `use_pem`, plus `getrandom` 0.2 with feature `js` to supply
`rand 0.8` entropy. Every other target, including native and WASI, SHALL keep
the workspace `jsonwebtoken` dependency with `aws_lc_rs`; camel-auth's own
native package graph SHALL have the unchanged closure. The gate SHALL NOT
extend the `rust_crypto`/`getrandom`-`js` selection to WASI without a
separate verified check, and WASI behaviour of that backend is unverified.

Target tables are per-dependency declarations, not global backend
exclusivity: Cargo feature unification is graph-wide. A graph that enables
`jsonwebtoken/rust_crypto` alongside `aws_lc_rs` (including a native graph)
unifies both features on the single `jsonwebtoken` node; jsonwebtoken then
auto-selects neither CryptoProvider and requires an explicit
`CryptoProvider::install_default` before verification. All closure and
reachability claims in this capability are scoped to camel-auth's own
package graph / the graph where its target-gated backend is the enabled
provider, and no exclusivity is claimed.

#### Scenario: wasm32-unknown-unknown selects the pure-Rust backend

- **GIVEN** `camel-auth` built for `wasm32-unknown-unknown` with `--no-default-features`, with no other crate enabling another jsonwebtoken backend
- **WHEN** the resolved dependency features of `jsonwebtoken` are inspected
- **THEN** `jsonwebtoken` enables `rust_crypto` and `use_pem`, does not enable `aws_lc_rs`, and `aws-lc-sys` is absent from the graph

#### Scenario: native and WASI keep the workspace backend in camel-auth's own graph

- **GIVEN** `camel-auth` built for a native target or `wasm32-wasip2` with no other crate enabling `jsonwebtoken/rust_crypto`
- **WHEN** the resolved dependency features of `jsonwebtoken` are inspected
- **THEN** `jsonwebtoken` enables `aws_lc_rs` and `default` as before, and the native package and feature closure is unchanged

#### Scenario: unified backend graph needs explicit provider installation

- **GIVEN** a graph (native or wasm32) that enables both `aws_lc_rs` and `rust_crypto` on `jsonwebtoken` (for example a native graph adding `jsonwebtoken/rust_crypto`)
- **WHEN** the resolved features and jsonwebtoken provider selection are inspected
- **THEN** both features are unified on one node, jsonwebtoken auto-selects neither provider, and verification requires `CryptoProvider::install_default`; design and audit text state this instead of claiming the target tables make backend selection exclusive

### Requirement: Kernel wasm target gating for tokio and disk offload

`camel-component-api` SHALL require `tokio` feature `net` only outside
`cfg(all(target_arch = "wasm32", target_os = "unknown"))`.
`camel-core` SHALL require `tokio` feature `fs` only outside that same cfg and
SHALL compile `disk_offload` / expose `DiskPayloadStore` only outside that
cfg. Native and WASI dependency sets for these features SHALL remain as on
main; WASI behaviour is not claimed by this change.

#### Scenario: wasm32-unknown-unknown omits net and fs

- **GIVEN** `camel-component-api` and `camel-core` built for `wasm32-unknown-unknown`
- **WHEN** their resolved tokio features and exported modules are inspected
- **THEN** `camel-component-api` has no `tokio/net` requirement, `camel-core` has no `tokio/fs` requirement, and `DiskPayloadStore` is not compiled

#### Scenario: native retains net, fs and DiskPayloadStore

- **GIVEN** the native build of `camel-component-api` and `camel-core`
- **WHEN** the crates are built and their public modules inspected
- **THEN** the native manifests and exports are unchanged from main (`tokio/net`, `tokio/fs`, `DiskPayloadStore` present)

### Requirement: Lockfile edges and closure stability

The change SHALL NOT add or remove any crate in `Cargo.lock`. The only
permitted lockfile changes are dependency edges: the target-gated
`camel-auth` edge to `getrandom 0.2.17`, and the `cargo update -p ahash`
result in which `ahash` drops its `getrandom 0.3.4` edge and `tempfile` moves
its `getrandom` edge from `0.3.4` to `0.4.4`. The native package/feature
closure, the `camel-cli` default closure and the `flavor-regular,exec` closure
SHALL be unchanged.

#### Scenario: lock update adds no packages

- **GIVEN** `Cargo.lock` before and after the change
- **WHEN** the package list is compared
- **THEN** the package set is identical; only the `camel-auth` target edge and the `ahash`/`tempfile` getrandom edges differ

#### Scenario: native package and CLI closures stay stable

- **GIVEN** the native dependency graph and the `camel-cli` feature-profile goldens on main
- **WHEN** the change's manifests and lockfile resolve natively
- **THEN** the native package+feature closure and both `camel-cli` closures match main, and the golden feature-profile tests pass without regeneration

### Requirement: Security evaluation of wasm32 crypto dependency exposure

The change SHALL record a security evaluation (a)-(d) in its design with
measured wasm32 dependency-graph command output for every ignored advisory
reachable on the kernel wasm32 path, an identification of the `camel-auth`
code paths and key operations that reach each crate, a proof by tests that
the JWT guarantees survive the backend swap, and a rewrite of the affected
`.cargo/audit.toml` exceptions. The evaluation SHALL establish that no
private-key or private-scalar operation is reachable in `camel-auth`
production code on that path. If any existing guarantee cannot be preserved,
the change SHALL stop and escalate to a human ticket rather than waive or
widen an exception.

#### Scenario: reachable advisory crates are enumerated

- **GIVEN** the probe tree with the target-gated `camel-auth` backend
- **WHEN** `cargo tree --target wasm32-unknown-unknown -e normal -i` is run for each ignored advisory crate on each kernel crate
- **THEN** `rsa`, `crypto-bigint` and `curve25519-dalek` are recorded as reachable through `camel-auth -> jsonwebtoken 11.1.0 (rust_crypto)`, and `smartstring` and `libsqlite3-sys` are recorded as absent from the kernel wasm32 graphs

#### Scenario: no secret key operation is reachable

- **GIVEN** the production `camel-auth` source and the `jsonwebtoken`/`rsa` sources on the pure-Rust path
- **WHEN** every path from `LocalJwtValidator` to the crypto crates is read
- **THEN** the only operation is RS256 public-key verification (`Pkcs1v15Sign` verify using public `(n, e)`); `EncodingKey`/`encode` occur only in test code, and ES*/EdDSA/P-384 signing paths are unreachable because the algorithm pin rejects them before backend selection

#### Scenario: audit exceptions are truthful and removal conditions updated

- **GIVEN** `.cargo/audit.toml` after the rewrite
- **WHEN** the entries for RUSTSEC-2023-0071, RUSTSEC-2026-0387 and RUSTSEC-2026-0620 are read
- **THEN** each states its wasm32 reachability via `camel-auth` and the SurrealDB chain, its wasm32-specific justification, and a removal condition that includes the `camel-auth` wasm32 backend; `cargo audit` passes

#### Scenario: unkeepable guarantee escalates instead of waiving

- **GIVEN** any finding that a production private-key/private-scalar operation is reachable, or that the algorithm pin, audience, issuer or expiry guarantee cannot be kept
- **WHEN** the evaluation closes
- **THEN** the change stops and opens a human ticket with the escalation options; no exception is widened and no guarantee is weakened

### Requirement: JWT verification guarantees on the pure-Rust backend

The `camel-auth` JWT verification contract SHALL hold unchanged on the
pure-Rust backend: only RS256 is accepted (HS256/HS384/HS512, PS*, RS384/512,
ES*, EdDSA rejected at the algorithm gate and `none` rejected by the JWT
header parser), keys are RSA public verification keys only, audience and
issuer binding are enforced fail-closed under constructor and request-scoped
constraints, and expired tokens return `TokenExpired`.

#### Scenario: non-RS256 algorithms are rejected at the algorithm gate

- **GIVEN** the permanent test `rejects_non_rs256_at_algorithm_gate` with a validator configured from an RS256 RSA public key on a single-provider graph
- **WHEN** tokens signed with HS256/384/512 or PS256/384/512 or RS384/512, or carrying headers ES256/ES384/EdDSA, are presented
- **THEN** every token is rejected as `AuthError::TokenInvalid` with message exactly `"InvalidAlgorithm"` — the jsonwebtoken allowlist rejection that occurs before verifier/key processing — and no signing or private-key operation occurs

#### Scenario: none is rejected by the header parser as a separate case

- **GIVEN** the permanent test `rejects_none_at_header_parser` with the same validator
- **WHEN** a token whose header has `"alg":"none"` is presented
- **THEN** it is rejected as `AuthError::TokenInvalid` with a message starting `"invalid JWT header:"` (jsonwebtoken has no `none` variant), tested separately from the algorithm-allowlist matrix

#### Scenario: rejection tests distinguish early algorithm rejection from later failures

- **GIVEN** the permanent rejection tests and a probe run with the allowlist temporarily broadened to include ES*/EdDSA (the probe used all 12 jsonwebtoken algorithms)
- **WHEN** the broadened probe runs those tests
- **THEN** the exact-reason assertions fail (the later failure is `InvalidKeyFormat` / signature failure, not `InvalidAlgorithm`), proving the tests would fail if an algorithm were added to the allowlist rather than passing on a generic `TokenInvalid` match

#### Scenario: valid RS256 public-key token passes

- **GIVEN** an RS256 token signed by the test private key and a validator holding only the matching public key
- **WHEN** the token is presented
- **THEN** verification succeeds and the mapped principal is returned

#### Scenario: audience, issuer and expiry remain enforced

- **GIVEN** the retained guarantee tests `jwt::tests::rejects_wrong_audience`, `jwt::tests::rejects_expired_token`, `token_authenticator::tests::{issuer_not_accepted_rejects, audience_mismatch_rejects, empty_constructor_audience_fails_closed, empty_constructor_issuer_fails_closed}`, and the expiry tests `authn_cache::tests::expired_token_not_served_from_cache` / `introspection_auth::tests::{introspection_rejects_expired_token, introspection_rejects_not_yet_valid_token}`
- **WHEN** a token has a wrong audience, a wrong issuer, or an expired `exp`
- **THEN** wrong audience and issuer return `TokenInvalid` and expired tokens return `TokenExpired`; the public-only fixture tests in `jwt::tests` (`validates_valid_token`, `MockJwks` using `TEST_RSA_PUBLIC_PEM`, key alg/use mismatch tests) remain unchanged

#### Scenario: contract tests pass with the pure-Rust backend

- **GIVEN** a native probe build selecting the same `rust_crypto` backend for `camel-auth`
- **WHEN** the existing camel-auth contract tests run
- **THEN** they pass, and the new algorithm-pin rejection tests pass under the native lane as well

### Requirement: CI wasm32 kernel check step

The CI workflow SHALL run the documented kernel wasm32 check as a
compile-only step (no runtime, no support claim), installing both wasm
targets. The step SHALL invoke the same per-crate commands, flags and feature
selections as the contributor documentation; workflow changes remain subject
to human ownership.

#### Scenario: CI runs the documented commands

- **GIVEN** the CI workflow on a pull request
- **WHEN** the wasm32 kernel check job runs
- **THEN** it runs the seven per-crate `wasm32-unknown-unknown` checks with `RUSTFLAGS='--cfg getrandom_backend="wasm_js"'` and `--no-default-features` on `camel-auth` and `camel-component-api`, followed by `cargo check -p camel-api --target wasm32-wasip2`, and a failure fails the job

