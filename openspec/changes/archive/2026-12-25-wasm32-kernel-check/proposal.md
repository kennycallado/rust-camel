# Proposal: wasm32-kernel-check

## Why

The portability mission wants compile-only evidence that the kernel crates are
free of native-only dependency assumptions, without declaring any new supported
platform (OD-4: release-matrix targets remain the supported distribution
targets). Today main cannot compile the kernel for
`wasm32-unknown-unknown`: the remaining blockers are `tokio/net` in
`camel-component-api`, `tokio/fs` + `DiskPayloadStore` in `camel-core`,
`jsonwebtoken` selecting the C-backed `aws_lc_rs` backend in `camel-auth`, and
an `ahash` lockfile edge that pulls two `getrandom` candidates on that target.

The pure-Rust `jsonwebtoken` backend makes `camel-auth` itself reach crates
covered by existing RUSTSEC exceptions (`rsa`, `p384`/`crypto-bigint`,
`curve25519-dalek`). The old `.cargo/audit.toml` statement that `camel-auth`
never reaches those crates becomes false on the wasm32 path, so the change
must record a fresh security evaluation and rewrite the exceptions truthfully.
Bd: rc-kbu4x.4 (child of rc-kbu4x). Depends on rc-kbu4x.1, .2, .3 (landed).

**Escalation verdict:** the security evaluation holds — camel-auth's wasm32
path performs public-key RS256 verification only, never a private-key or
private-scalar operation, and the algorithm pin, audience, issuer and expiry
guarantees survive the backend swap. No escalation is triggered.

## What Changes

- **Documented kernel check (experimental evidence).** Add the exact
  compile-only command set to the contributor docs (CONTRIBUTING.md):
  seven kernel crates (`camel-api`, `camel-processor`, `camel-core`,
  `camel-dsl`, `camel-builder`, `camel-auth`, `camel-component-api`) checked
  individually on `wasm32-unknown-unknown` with
  `RUSTFLAGS='--cfg getrandom_backend="wasm_js"'`, with
  `--no-default-features` for `camel-auth` and `camel-component-api`; plus
  `cargo check -p camel-api --target wasm32-wasip2`. The docs state explicitly
  that this is experimental compile-only evidence, not a support claim.
- **CI step.** Add a compile-only CI job/step running the documented checks
  on both wasm targets. Workflow changes remain subject to human ownership.
- **camel-auth backend gate.** Native and WASI keep the workspace
  `jsonwebtoken` (`aws_lc_rs`). Only
  `cfg(all(target_arch = "wasm32", target_os = "unknown"))` selects
  `jsonwebtoken = { version = "11", default-features = false, features = ["rust_crypto", "use_pem"] }`
  and `getrandom 0.2` (renamed `getrandom02`) with feature `js`. The gate
  aligns with the `camel-api` clock/entropy gate; WASI is deliberately not
  switched (unverified), and camel-auth's own native dependency closure is
  unchanged. Target tables are dependency declarations, not global backend
  exclusivity: a graph that also enables `jsonwebtoken/rust_crypto`
  (including a native graph) unifies both features on the single
  `jsonwebtoken` node and requires an explicit `CryptoProvider::install_default`
  before verification.
- **Target-gated kernel features.** `camel-component-api` moves `tokio/net`
  to a `cfg(not(all(target_arch = "wasm32", target_os = "unknown")))` table;
  `camel-core` does the same for `tokio/fs`, and `disk_offload` /
  `DiskPayloadStore` are compiled only outside that cfg. Same predicate as
  the clock gate; WASI behaviour is left unchanged/unclaimed.
- **Lockfile edges.** `cargo update -p ahash` unifies the two `getrandom`
  candidates: `ahash` drops its `getrandom 0.3.4` edge and `tempfile` moves
  its `getrandom` edge `0.3.4 -> 0.4.4`; no package is added or removed.
  `camel-auth` gains only a `getrandom 0.2.17` dependency edge for its
  target-gated block. Native package sets and `camel-cli` default and
  `flavor-regular,exec` feature closures do not change.
- **Security evaluation (a)-(d)** recorded in `design.md` with measured
  `cargo tree -i` output on the integrated tree: `rsa`, `crypto-bigint` and
  `curve25519-dalek` become reachable via `camel-auth` on the wasm32 path;
  `smartstring` and `libsqlite3-sys` are not in any kernel wasm32 crate tree.
  All reachable operations are public-key RS256 verification; no private-key
  or private-scalar operation is reachable.
- **`.cargo/audit.toml` rewrite.** RUSTSEC-2023-0071, RUSTSEC-2026-0387 and
  RUSTSEC-2026-0620 get wasm32-specific reachability and justification text
  (keeping the SurrealDB reasons), plus removal conditions that now also
  depend on camel-auth's wasm32 backend. `cargo audit` stays green.
- **Tests.** Add permanent algorithm-pin rejection tests that assert the
  specific `TokenInvalid("InvalidAlgorithm")` reason for HS*, PS*, ES*,
  EdDSA and RS384/512 (proving rejection at the allowlist gate before
  verifier/key processing), a separate `none` header-parser rejection case, a
  valid RS256 public-key baseline, and keep the existing audience/issuer/
  expiry contract tests; the full camel-auth native suite is also run against
  the same `rust_crypto` backend in the evidence probe. Existing contract
  tests are unchanged in semantics.

Affected crates: `camel-auth`, `camel-component-api`, `camel-core`,
`camel-builder` (checked only, no manifest edit expected), `camel-api`
(already target-gated by rc-kbu4x.2), `camel-processor`, `camel-dsl`; root
`Cargo.lock`, `.cargo/audit.toml`, `CONTRIBUTING.md`,
`.github/workflows/ci.yml`.

## Acceptance criteria

- Each of the seven kernel crates passes its own
  `wasm32-unknown-unknown` check command (with the stated feature flags), and
  `camel-api` passes on `wasm32-wasip2`.
- camel-auth's wasm32 gate is
  `cfg(all(target_arch = "wasm32", target_os = "unknown"))`; camel-auth's
  own native package dependency closure is unchanged (target tables do not
  make backend selection exclusive).
- The design contains the measured security evaluation (a)-(d) command
  output; `.cargo/audit.toml` rationale for RUSTSEC-2023-0071,
  RUSTSEC-2026-0387 and RUSTSEC-2026-0620 is rewritten for the wasm32 path
  with updated removal conditions and graph-scoped backend wording; the
  algorithm pin, audience, issuer and expiry guarantees are demonstrated by
  tests (HS*/PS*/ES*/EdDSA rejected with the specific `InvalidAlgorithm`
  reason, `none` rejected by the header parser); `cargo audit` passes. No guarantee is waived; any unkeepable guarantee
  escalates to a human ticket.
- No new crate enters `Cargo.lock` beyond dependency edges; the `ahash`
  native edge diff is recorded; `cargo xtask lint-publish-registration`,
  `lint-publish-cycles` and `lint-component-deps` pass.
- `camel-auth` and `camel-component-api` COMPONENT LANE rows pass, together
  with all three unconditional `camel-core` AGENTS.md rows
  (`cargo test -p camel-core --test hexagonal_architecture_boundaries_test`,
  `cargo test -p camel-core --lib --features test-support`,
  `cargo test -p camel-test --features integration-sql --test sql_deadline_ordering`);
  the `camel-cli` default and `flavor-regular,exec` closures stay unchanged.
- A CI step runs the documented wasm32 check (compile-only, no support
  claim); CI workflow changes are reviewed under human ownership.

## Risk budget

Acceptable: target-specific manifest tables for the three crates, one
lockfile edge update (`ahash`/`tempfile`), audit rationale text rewrite,
documentation of experimental evidence, CI job addition.
Out of bounds: any supported-platform claim, a CI lane supporting wasm runs,
Worker code, non-kernel crates, new crates in `Cargo.lock`, changing the
native crypto backend, extending the rust_crypto/getrandom-js gate to WASI
without a check, weakening any auth guarantee, or widening any RUSTSEC
exception.
