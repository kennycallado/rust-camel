# ADR-0106: TLS crypto provider policy (aws-lc-rs on native targets, one provider seam)

- Date: 2026-12-09
- Status: Accepted by the owner, 2026-12-09. Migration complete: mission 1
  (bd `rc-2bofp`) landed the provider seam and the feature flip; mission 2
  (bd `rc-nzz4t`) landed the `rustls` 0.23.48 and `ureq` 3.6.0 bump that
  Dependabot PR #88 carried. The hold on the pair is released.
- Source: expert ruling `@experts/e_opus`, 2026-12-09, requested by the owner
  after PR #88 failed the clippy gate.
- Amends: [ADR-0093](0093-mail-component-posture-and-header-classes.md) (the
  sentences "IMAP pins ring" and "`camel-cli` installs ring", see Decision 6)
- Cross-refs: [ADR-0036](0036-bridge-ipc-mtls.md) (bridge mTLS, rcgen
  certificates), [ADR-0090](0090-pre-1.0-compatibility-policy.md) (no compatibility shims
  pre-1.0), bd `rc-2bofp`

## Context

### The trigger

The workspace declares `rustls = { version = "0.23", features = ["ring"] }`.
57 call sites in 32 files name `rustls::crypto::ring::default_provider()`.
Most of them call `.install_default()`. Some pass the provider to
`builder_with_provider`. `rustls` 0.23.48 marks `default_provider` in the
ring module `#[deprecated(since = "0.23.48", note = "no support for
post-quantum algorithms")]`. The clippy gate runs with `-D warnings`, so
Dependabot PR #88 went red at the time. The conductor held `rustls` at
0.23.47 and `ureq` at 3.5.2 until this ADR decided the provider question.
The hold ended when Mission 2 landed the pair (bd `rc-nzz4t`).

### The current state is already mixed

- `rustls` 0.23 default features are `aws_lc_rs`, `logging`,
  `prefer-post-quantum`, `std`, `tls12`. Several dependencies enable them, so
  `aws-lc-rs` and `aws-lc-sys` 0.45.0 compile in the native build today. The
  cmake and nasm cost is already paid.
- `aws-lc-rs` reverse dependencies in `Cargo.lock`: `jsonwebtoken`,
  `object_store`, `quinn-proto`, `rustls`, `rustls-webpki`.
- `ring` reverse dependencies: `hickory-proto`, `quinn-proto`, `rcgen`,
  `rustls`, `rustls-webpki`, `surrealdb`, `surrealdb-core` (ring only under
  `cfg(all(target_family = "wasm", target_os = "unknown"))`), `x509-parser`.
- Because both rustls provider features are on, rustls cannot select a
  process default from its features. `camel-cli` therefore installs ring at
  start (`main.rs`, comment "explicit selection is required to avoid a
  runtime panic"). Libraries and tests call `install_default` again, with
  `let _ =`, so the first caller in a process wins.
- `camel-http` already falls back to `rustls::crypto::aws_lc_rs::default_provider()`
  when no process default exists (`tls.rs`, `fallback_crypto_provider`).
  The process provider is ring under `camel-cli` and aws-lc-rs elsewhere.
- `prefer-post-quantum` is on, but it has no effect: ring does not implement
  ML-KEM, so the installed provider offers no post-quantum key exchange.
- `native-tls` has zero reverse dependencies. `openssl-sys` has one:
  `rdkafka-sys` (librdkafka's own C TLS stack).
- `ureq` is a dependency of `scripts/xtask` only. It is not in any runtime
  crate.

### External guidance

The Rust Foundation post "Rust, Post-Quantum Cryptography, and You"
(2026-12-04) follows the NSA release of 2026-12-02. CISA, Mozilla, OpenAI,
Anthropic, AWS, Chrome and Cloudflare recommend shorter post-quantum
timelines. The post recommends:

- update rustls consumers to 0.23.48;
- update `ureq` to 3.6.0, which moves its default backend from ring to
  aws-lc-rs;
- use the aws-lc-rs provider (the rustls default) or `rustls-graviola`;
- "all users of ring migrate to a PQ supporting library". ring has no
  post-quantum support.

rustls has used a hybrid post-quantum key exchange (`X25519MLKEM768`) by
default since 0.23.27, through `prefer-post-quantum`.

### The owner's requirement

The owner prefers ring because aws-lc-rs is owned by AWS. This ADR records
that preference as a requirement: **the project must not depend on one
vendor's crypto library in a way that it cannot reverse.**

Two facts limit how far the requirement goes:

1. ring is not independent of a large vendor. Its cryptography derives from
   BoringSSL (Google lineage). One person maintains it. aws-lc-rs is AWS's
   fork of the same lineage. Both are single-steward libraries.
2. aws-lc-rs is already in the native build. Keeping ring as the installed
   provider does not remove AWS code from the binary. It only removes the
   post-quantum key exchange.

The criterion for ring that survives is technical: ring supports
`wasm32-unknown-unknown` (`wasm32_unknown_unknown_js`, `build.rs` WASM32
branch). aws-lc-sys has some wasm awareness, but `wasm32-unknown-unknown`
support is not established. Vendor independence is not a criterion that ring
satisfies better than aws-lc-rs.

### Wasm targets today

The portable kernel (`camel-api`) is the only crate built for a wasm host
target. It has no rustls dependency. The `camel-component-wasm` guests build
for `wasm32-wasip2` and open no TLS connections. No wasm target needs a TLS
provider today.

## Decision

### 1. Provider per target

| Target | TLS provider | Reason |
| --- | --- | --- |
| Native (Linux, macOS, Windows) | rustls with aws-lc-rs, `prefer-post-quantum` on | post-quantum key exchange; already in the build |
| `wasm32-wasip2` guests | none | guests open no TLS |
| `wasm32-unknown-unknown` (`camel-api`) | none | the kernel has no TLS |
| librdkafka (`camel-component-kafka`) | OpenSSL, unchanged | C library, outside rustls |

If a wasm target needs TLS in the future, a new ADR selects its provider.
ring is the expected candidate for `wasm32-unknown-unknown`, under a target
`cfg`. This ADR does not add that path.

### 2. The rustls feature set

The workspace `rustls` and `tokio-rustls` entries use the rustls default
provider feature (`aws_lc_rs`) with `prefer-post-quantum`. No workspace
manifest enables a ring provider feature on a TLS crate: `rustls/ring`,
`tokio-rustls/ring`, `lettre/ring`, `lapin/rustls--ring`, `tonic/tls-ring`.
The per-crate `rustls = { ..., features = ["ring"] }` entries in
`camel-platform-kubernetes`, `camel-mqtt` and `camel-component-grpc` move to
`rustls = { workspace = true }`.

When only `aws_lc_rs` is on, rustls selects the process default from its
features. The runtime panic that forced the explicit `install_default` in
`camel-cli` no longer applies.

### 3. One provider seam

`camel-component-api` owns one TLS provider module. It exposes:

- a function that returns the process provider as `Arc<CryptoProvider>`: the
  installed process default when one exists, otherwise the aws-lc-rs default
  provider. This is the existing `camel-http` `fallback_crypto_provider`
  rule, promoted to the shared crate;
- a function that installs the aws-lc-rs provider as the process default.
  Only a binary entry point (`main`) calls it.

The mission picks the names. The rules are binding:

- A library crate never calls `CryptoProvider::install_default`. It builds
  every `ClientConfig` and `ServerConfig` with `builder_with_provider` and the
  seam's provider.
- Binaries (`camel-cli`, `camel-fake-bridge`, `jms_crash_probe`, benchmark
  contenders, examples) install the provider once, through the seam, before
  any TLS client starts.
- Tests do not install a provider. They build configs through the seam, or
  rely on the rustls feature default.
- No source file names `rustls::crypto::ring` or
  `rustls::crypto::aws_lc_rs` outside the seam. A `clippy.toml`
  `disallowed-methods` entry for `rustls::crypto::CryptoProvider::install_default`
  and for both `default_provider` functions enforces this. The seam carries
  the only `#[expect(clippy::disallowed_methods, reason = ...)]`.

The seam is the answer to the owner's requirement. A change of provider (for
example to `rustls-graviola`, or to a future ring with ML-KEM) is one module
and one feature set, not 57 call sites.

### 4. Post-quantum key exchange: now, by default

Every rustls endpoint (client and server) offers `X25519MLKEM768` first, from
the moment Mission 1 lands. Reasons:

- Integration traffic crosses networks that the operator does not own, and
  much of it has a long confidentiality lifetime (personal data, business
  messages). A recorded session can be decrypted when a quantum computer
  exists ("harvest now, decrypt later"). Key exchange is the exposed part.
- The cost is close to zero. The group is a hybrid with X25519. A peer that
  does not support it negotiates X25519. The provider is already compiled.
- Loopback endpoints (the ADR-0036 bridge IPC) gain nothing, but they use the
  same provider. A separate classical-only configuration adds a second path
  for no benefit.

Post-quantum signatures and certificates are not in scope. The WebPKI has no
post-quantum certificates yet. A later ADR decides that when CAs issue them.

### 5. Providers outside rustls

- **librdkafka / OpenSSL**: unchanged. Kafka TLS uses librdkafka's OpenSSL
  stack. Its post-quantum capability depends on the OpenSSL version that
  `rdkafka-sys` links. This ADR does not change it (see "What this ADR does
  not claim").
- **native-tls**: not used, and not allowed. A new edge to `native-tls`
  needs an ADR.
- **ring as a non-TLS dependency**: allowed. `rcgen` (ADR-0036 certificates),
  `x509-parser`, `hickory-proto`, `quinn-proto` and `rustls-webpki` keep ring
  where their own features select it. These uses are signatures, parsing and
  DNS, not TLS key exchange. Each of these crates has an aws-lc alternative
  (`rcgen/aws_lc_rs`, `x509-parser/verify-aws`, `hickory-proto/dnssec-aws-lc-rs`,
  `quinn-proto/aws-lc-rs`). A flip is optional and has no post-quantum effect.

### 6. Amendment to ADR-0093

"IMAP TLS uses rustls with the ring provider" becomes "IMAP TLS uses the
process provider from the shared seam". "`camel-cli` installs ring as the
default at startup" becomes "`camel-cli` installs aws-lc-rs through the seam".
IMAP and SMTP then use the same provider. The ADR-0093 posture rules
(STARTTLS default, implicit TLS, `allowCleartext`, `caFile`) do not change.

## Consequences

Easier:

- rustls endpoints negotiate a post-quantum hybrid key exchange with peers
  that support it.
- One provider in one process. The "first `install_default` wins" race and
  the ring-versus-aws-lc-rs split between `camel-cli` and `camel-http`
  disappear.
- `rustls` 0.23.48 and `ureq` 3.6.0 land without any `#[allow(deprecated)]`.
- A future provider change touches one module.

Harder:

- The installed provider comes from one AWS-maintained library. The owner's
  concern stays true. The seam makes the choice reversible. It does not make
  it vendor-neutral.
- The ClientHello is about 1.2 KB larger. A middlebox that drops large
  ClientHello messages breaks the handshake. rustls has no per-endpoint
  classical-only option in this ADR. An operator report of such a failure
  needs a follow-up decision.
- ring stays in the native build through non-TLS crates. The build compiles
  two crypto libraries, as it does today.
- `aws-lc-sys` needs cmake and a C toolchain on every native build target.
  This is already true.

## Migration

ADR-0090 applies. There is no compatibility shim and no opt-out flag.

1. **Mission 1: provider seam and feature flip** (bd `rc-2bofp`, re-scoped —
   landed 2026-12-10). Stayed on `rustls` 0.23.47. Owns: the workspace and per-crate manifest
   entries of Decision 2, the seam of Decision 3, every one of the 57 sites,
   the `clippy.toml` guard, the ADR-0093 amendment, and the CONTEXT deltas.
   The flip and the call-site move are one change: removing the ring
   features breaks every ring reference at compile time, so they cannot land
   separately. It must prove:
   - `cargo tree --workspace --all-features -e features -i rustls` shows no
     `ring` feature edge into rustls. The park report lists the output.
   - No workspace source names `rustls::crypto::ring`. The clippy gate fails
     on a reintroduced `install_default` outside the seam.
   - One in-process handshake test: a client and a server built through the
     seam negotiate `X25519MLKEM768`
     (`negotiated_key_exchange_group()`). A second case pins that a
     classical-only server still completes the handshake with X25519.
   - The integration lane of every touched crate (AGENTS.md
     `## COMPONENT LANES`), the full clippy gate, and the `camel-api`
     wasm check stay green.
2. **Mission 2: dependency bump** (bd `rc-nzz4t` — landed 2026-12-10). Takes
   `rustls` 0.23.48 (rebase of
   Dependabot PR #88) and `ureq` 3.6.0 (xtask only). It must prove the clippy
   gate is green with zero new `allow(deprecated)` and that the `Cargo.lock`
   diff adds no new `-sys` crate. It must not start before Mission 1 lands.

No third mission is scheduled. A flip of the non-TLS ring users
(Decision 5) is backlog work, and only the owner can request it.

## What this ADR does not claim

- It does not claim vendor independence. aws-lc-rs and ring both derive from
  BoringSSL and each has one steward. The seam makes the provider
  replaceable. It does not remove the dependency.
- It does not claim FIPS compliance. The `fips` feature is not enabled.
- It does not claim post-quantum authentication. Certificates and signatures
  stay classical.
- It does not claim post-quantum TLS for Kafka. librdkafka uses OpenSSL, and
  this ADR did not verify which OpenSSL version `rdkafka-sys` links.
- It does not remove ring from the native build.
- It does not select a TLS provider for any wasm target.
- It does not claim that every third-party client follows the process
  default. A dependency that builds its own provider (for example `ureq`
  inside `xtask`) uses its own feature selection. Mission 1 lists any
  runtime dependency of that kind that it finds.
