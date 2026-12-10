# Proposal: tls-provider-seam

## Why

rustls 0.23.48 deprecates `rustls::crypto::ring::default_provider()` (no
post-quantum key-exchange support) and the clippy gate runs with
`-D warnings`, so every future rustls bump is blocked. ADR-0106 (accepted
2026-12-09, commit d6e445e20) decided the direction: native targets move to
aws-lc-rs with `prefer-post-quantum` key exchange, ring stays confined to
non-TLS roles, and one provider seam in `camel-component-api` owns the
choice. Mission 1 of that ADR (bd rc-2bofp). Today the workspace pins
`rustls/features = ["ring"]` on seven manifest surfaces and 55 call sites in
30 source files name `rustls::crypto::ring::default_provider()` (46 of them
call `install_default()`), while aws-lc-rs already compiles in every native
build through rustls default features.

## What Changes

- One provider module in `camel-component-api` (`tls_provider`): a resolver
  (process default when installed, else the aws-lc-rs default provider — the
  promoted `camel-http` `fallback_crypto_provider` rule; pure, never
  installs) and an installer for binary entry points only (Ok once, then Err
  with the installed provider; never replaces, never panics).
- Feature flip closing the WHOLE rustls ring feature graph, verified
  tree-level: the seven mission surfaces (workspace `rustls`,
  `tokio-rustls`, `lapin`, `lettre`, fake-bridge `tonic`, per-crate `rustls`
  in grpc/mqtt/kubernetes) plus five dependency-default edges the tree
  exposed — workspace `kube` (default carries `ring` → aws-lc-rs feature
  set), `testcontainers` + `testcontainers-modules` (default = `ring` →
  `aws-lc-rs`), camel-sql's `sqlx/tls-rustls` (ring alias →
  `tls-rustls-aws-lc-rs`), xtask's `ureq` (default rustls is ring in 3.5.2 →
  `rustls-no-provider`, no version bump).
- ALL provider call sites move onto the seam in the same change, swept
  workspace-wide over BOTH namespaces (`rustls::crypto::ring` and
  `rustls::crypto::aws_lc_rs`) across crates/, benchmarks/ contenders, and
  xtask: libraries build configs with `builder_with_provider(seam)` (SMTP
  resolves through lettre's own aws-lc-rs feature, not a wrapped builder);
  tests stop installing and rely on the single enabled provider; binary
  mains (cli, fake-bridge, jms_crash_probe, camel-bench, benchmark
  contenders, xtask) install through the seam — xtask must, because its
  providerless ureq panics without a process default (probe-verified).
  `camel-fake-bridge` and `xtask` gain the camel-component-api dependency —
  no local-seam fallback (one seam, ADR-0106 §3). The grpc producer's
  test-module aws-lc install is deleted with the flip (it must survive
  until then — see design.md for the tonic two-provider resolution
  constraint); `camel-mail/tests/tls_stack.rs` inverts from the ring-posture
  assertion to the seam posture.
- A `clippy.toml` `disallowed-methods` rule forbids
  `CryptoProvider::install_default`, `rustls::crypto::ring::default_provider`
  and `rustls::crypto::aws_lc_rs::default_provider` outside the seam; the
  seam file carries the only `#[expect(clippy::disallowed_methods)]`.
- `camel-http`'s `fallback_crypto_provider` and `tls_harness` delegate to
  the seam (they are the only sources naming `aws_lc_rs` outside a seam).
- Spec delta: `mail-component` "TLS posture" requirement inverts its
  ring-only claim to the seam/aws-lc-rs posture (all six unchanged scenarios
  preserved); new `tls-provider-seam` capability spec records the resolver/
  installer contract, ring confinement, and the post-quantum proof.
- Doc bookkeeping: ADR-0093 one-line superseded-in-part pointer; CONTEXT-MAP
  RabbitMQ/Mail entries, ADR-0093 index line, new ADR-0106 index line; crate
  CONTEXT.md files (camel-mail, camel-rabbitmq, camel-component-api,
  camel-http); manifest comments that name ring.

Explicitly excluded: rustls 0.23.48 / ureq 3.6.0 (ADR-0106 mission 2,
rc-nzz4t); librdkafka OpenSSL; native-tls; flipping ring in rcgen /
x509-parser / hickory / quinn / surrealdb-core (non-TLS roles); any TLS
behaviour change beyond the provider (protocol versions, verification,
root stores unchanged).

## Acceptance criteria

- Tree-level proof at BOTH scopes the ADR mandates:
  `cargo tree -p camel-cli -e features -i rustls`,
  `cargo tree --workspace -e features -i rustls`, and
  `cargo tree --workspace --all-features -e features -i rustls` show zero
  ring feature edges into rustls; every residual `ring` edge in
  `cargo tree -i ring` is a named non-TLS dependency
  (rcgen/x509-parser/hickory/quinn/rustls-webpki/surrealdb-core-wasm)
  justified in the park.
- Workspace-wide source proof over BOTH namespaces:
  `grep -rn 'rustls::crypto::ring'` and `grep -rn 'rustls::crypto::aws_lc_rs'`
  across crates/, benchmarks/, scripts/xtask return only the seam module and
  the `disallowed-methods` config text.
- Handshake proof: client/server through the seam (no process default
  installed) negotiate `X25519MLKEM768` on both sides; a classical-only
  (X25519-restricted) server still completes with `X25519` on both sides.
  Probed design-time on rustls 0.23.47 + aws-lc-rs 1.18.1 (see design.md).
- Seam semantics proof in isolated child processes: install-once (`Ok` then
  `Err`), resolver-after-install (installed provider wins),
  resolver-before-install (aws-lc-rs returned, process default left unset),
  and preinstalled-winner (seam never replaces an embedding process's
  provider — resolver result, installer `Err` payload, and process default
  are all `Arc::ptr_eq` to the preinstalled winner); the test runner itself
  never installs.
- xtask HTTPS smoke evidence: the smoke spawns the real `xtask` binary
  (whose `main` installs through the seam before dispatch) running an
  HTTPS-touching subcommand and asserts success; the test itself never
  installs (probe already demonstrated the underlying behavior against
  crates.io).
- Wasm proof unchanged: camel-api wasm trees show no rustls/ring/aws-lc
  crate on either wasm target, and the mission-696 wasip2 no-JS count stays
  0.
- Every touched crate's COMPONENT LANE row, the clippy registry command with
  zero new `#[allow]`/`#[expect]` outside the seam, the `feature_profiles`
  closure oracle, and `bash scripts/gates-local.sh` exit 0.
- `Cargo.lock` gains no new `-sys` crate (`aws-lc-sys` 0.45.0 stays) and no
  version bumps outside the feature flips (rustls 0.23.47, ureq 3.5.2).

## Risk budget

- The flip and the call-site move are one atomic change — splitting them
  breaks the build; this is accepted and is the reason the change is large
  but mechanical.
- aws-lc-rs is AWS-maintained (single steward): accepted by ADR-0106; the
  seam keeps the choice reversible.
- ~1.2 KB larger ClientHello (hybrid PQ share) may break middleboxes that
  drop large ClientHello messages: accepted by ADR-0106 ("no per-endpoint
  classical-only option"), follow-up decision if an operator reports one.
- Feature-unification surprises (a hidden edge still turning rustls `ring`
  on) are detected by the cargo-tree proofs, not by review alone.
