# Design: tls-provider-seam

## Approach

ADR-0106 §3 fixes the shape; this change is mission 1 of its migration. The
seam lives in `crates/components/camel-component-api/src/tls_provider.rs`
(beside `tls_source.rs`; rustls is an unconditional dep of the crate until
rc-kbu4x.3 lands, so no feature gate is needed). Two functions:

- `pub fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider>` —
  resolution is pure: it returns the installed process default
  (`get_default().cloned()`) when one exists; when none is installed it
  builds `Arc::new(aws_lc_rs::default_provider())` WITHOUT installing
  anything (no process-state mutation). This is the promoted
  `camel-http` `fallback_crypto_provider` rule (rc-jr2g8). An embedding
  process that installed its own provider first keeps it — the seam never
  overrides a winner.
- `pub fn install_process_default() -> Result<(), Arc<CryptoProvider>>` —
  returns `Ok(())` only if the seam wins the process's first installation.
  Otherwise it returns `Err` carrying the installed winner, read back with
  `CryptoProvider::get_default()` — rustls 0.23.47's
  `install_default` returns the REJECTED CANDIDATE in its `Err`
  (`OnceLock::set` semantics, `src/crypto/mod.rs:712-715`), so the seam
  reads the winner back itself. Only binary entry points and the seam's
  authorized isolated semantics-test children may call the installer. It
  never replaces the winner and never panics.

Both functions will carry `#[expect(clippy::disallowed_methods,
reason = "…")]` — but the attributes land together with the
`clippy.toml` rule in the flip task: an `#[expect]` without a live rule
is an unfulfilled-lint-expectation error under `-D warnings`, and a rule
without the flip fires on every surviving install. The seam file is the
only place in the workspace allowed to name a provider constructor or
call `install_default` in the END state.

Migration taxonomy (drives the task order below):

- **Constructions and library stock builders — safe pre-flip.** Any site
  that builds a config can move to `builder_with_provider(seam)` while
  ring features are still enabled: with an installed process default the
  seam returns it (identical behavior), without one it returns the
  aws-lc-rs provider explicitly (same suite set). This class includes the
  three library stock builders the spec's resolution requirement covers:
  `camel-http/src/lib.rs:1698` (`load_tls_config`),
  `camel-component-mcp/src/registry.rs:895`, `camel-ws/src/lib.rs:2342`,
  plus `tls_source.rs`, camel-http `tls.rs`/`tls_harness.rs`/`lib_tests.rs:11208`/
  `sse_tests.rs`, camel-mail `src/tls.rs`, the camel-ws/mcp test
  constructions (`wss_tls_test.rs:42`, `client_consumer_tests.rs:1093/1113`,
  `server_consumer_test.rs:452`), the camel-test `support/cxf.rs` pairs
  (`~386`, `~628`), and the rabbitmq test harness.
- **Installs guarding dependency-owned stock builders — delete only AT
  the flip.** Under the two-provider tree, removing a process default
  makes tonic, tokio-tungstenite, kube-client and `camel-bridge` stock
  builders panic (reproduced: rustls `crypto/mod.rs:249`, exit 101). This
  class: camel-jms ×6 (component.rs ×5, bridge_client_test.rs), camel-ws ×8
  (lib.rs ×7, wss_tls_test.rs), camel-component-grpc ×7 (tests/integration.rs
  ×6, producer/mod.rs `#[cfg(test)]` ×1), camel-platform-kubernetes ×8
  (platform_service ×2 — including the `pub fn ensure_rustls_provider`
  wrapper and its lib.rs re-export — readiness_gate ×5, wiring_test ×1),
  camel-cli's compiled_asset_roundtrip_test harness child, and
  camel-test's `install_crypto_provider()` helper (support/mod.rs:184)
  with its ~301 call sites in 45 files plus `business_error_http_test.rs`
  ×1. The kubernetes wrapper deletion also removes its two camel-test
  callers (`kubernetes_test.rs`, `master_kubernetes_test.rs`).
- **Binary mains — switch to the seam installer pre-flip.** A fresh
  process has no default, so `install_process_default()` installs
  aws-lc-rs; dependency stock builders then resolve an explicit default.
  camel-cli, camel-fake-bridge, jms_crash_probe, camel-bench, the two
  benchmark contenders, xtask.

`clippy.toml` gains three `disallowed-methods` entries:
`rustls::crypto::CryptoProvider::install_default`,
`rustls::crypto::ring::default_provider`,
`rustls::crypto::aws_lc_rs::default_provider`. With ring features gone the
ring paths no longer resolve anywhere (the entries stay as tripwires for
future re-introduction).

Semantics evidence (process-global state cannot be asserted in-process):
unit tests spawn isolated child processes (the test binary re-invoked via
`std::process::Command` with an env flag — the standard pattern for
process-globals; runs in the camel-component-api lane, no install ever
happens in the test runner itself). Four children cover:
install-once (`Ok` then `Err`), resolver-after-install (returns the
installed provider), resolver-before-install (returns the aws-lc-rs
default and leaves the process without a default), and preinstalled-winner:
the child first installs a DISTINGUISHABLE provider directly (a provider
value built in the test), then calls the seam — the resolver result, the
installer's `Err` payload, and `CryptoProvider::get_default()` must all be
`Arc::ptr_eq` to that same winner, proving the seam never replaces a
first-installed provider.

### Feature flip — the whole ring feature graph, one commit

The seven surfaces named in the mission order are necessary but NOT
sufficient: the workspace feature tree (verified 2026-12-10 in this
worktree) shows five more rustls-`ring` edges selected by default features
of workspace dependencies. All flip together:

| Surface | Before | After | Verified upstream fact |
| --- | --- | --- | --- |
| workspace `rustls` | `features = ["ring"]` | drop the feature line | default features give `aws_lc_rs` + `prefer-post-quantum` + `tls12` |
| workspace `tokio-rustls` | `["ring","tls12"]` | `["aws_lc_rs","tls12"]` | provider feature name |
| workspace `lapin` | `rustls--ring` | `rustls--aws_lc_rs` (underscore) | lapin 4.13.0 (locked) → amq-protocol 10.9.0 → amq-protocol-tcp `rustls--aws_lc_rs` → tcp-stream 0.34.19 → rustls-connector 0.23.12 chain all have aws_lc_rs features; `rustls-connector/rustls--aws_lc_rs` = `futures-rustls?/aws-lc-rs` + `rustls/aws_lc_rs` + `rustls/prefer-post-quantum`, closing the `futures-rustls/ring` edge that only the `--all-features` tree shows |
| workspace `lettre` | `"ring"` | `"aws-lc-rs"` | lettre 0.11 provider feature |
| camel-fake-bridge `tonic` | `tls-ring` | `tls-aws-lc` | tonic 0.14.9 names it `tls-aws-lc` (not `tls-aws-lc-rs`) |
| grpc / mqtt / kubernetes per-crate `rustls` | `{ version = "0.23", features = ["ring"] }` | `rustls.workspace = true` | ADR-0106 §2 |
| workspace `kube` | `features = ["runtime","derive"]` (default carries `ring`) | `default-features = false, features = ["client","rustls-tls","aws-lc-rs","runtime","derive"]` | kube 5.2.0 `default = ["client","rustls-tls","ring"]`; `aws-lc-rs` = `kube-client?/aws-lc-rs` = `hyper-rustls?/aws-lc-rs` |
| workspace `testcontainers` | default (0.27.3 `default = ["ring"]`) | `default-features = false, features = ["aws-lc-rs", …]` | `aws-lc-rs = ["bollard/aws-lc-rs"]`; compose in `blocking` if a consumer uses it |
| workspace `testcontainers-modules` | default (0.15.0 `default = ["ring"]`) | `default-features = false, features = ["aws-lc-rs","kafka","postgres","redis"]` | `aws-lc-rs = ["testcontainers/aws-lc-rs"]`; camel-test adds `k3s` additively |
| camel-sql `tls` feature | `sqlx/tls-rustls` | `sqlx/tls-rustls-aws-lc-rs` | sqlx 0.9.1: `tls-rustls` aliases `tls-rustls-ring`; `tls-rustls-aws-lc-rs` exists |
| xtask `ureq` | `ureq = "3"` (default = `["rustls","gzip"]`; ureq 3.5.2's `rustls` hardwires `_ring`, and 3.5.2 has NO aws-lc TLS feature) | `default-features = false, features = ["rustls-no-provider","rustls-webpki-roots","gzip"]` PLUS `camel-component-api.workspace = true` and an install through the seam in `xtask::main` before dispatch | PROBE 2026-12-10: providerless ureq 3.5.2 PANICS without a process default (locked `src/tls/rustls.rs:139-159` `ring_if_enabled` — "never pick up a default from feature flags alone"); with the seam install, a webpki-roots-verified HTTPS GET succeeds. No ureq version bump (3.6.0 stays mission 2) |

Manifest comments that name ring (workspace lapin/lettre/tokio-rustls
blocks, rabbitmq manifest note, and any comment found by grep) are
rewritten to the aws-lc-rs posture in the same commit.

Acceptance is tree-level, not manifest-level, over BOTH scopes the ADR
mandates: after the flip, `cargo tree --workspace -e features -i rustls`,
`cargo tree --workspace --all-features -e features -i rustls`, and
`cargo tree -p camel-cli -e features -i rustls` show zero `ring` feature
edges into rustls. ring REMAINS in the graph only as a direct dependency of
non-TLS crates (rcgen, x509-parser, hickory-proto, quinn-proto,
rustls-webpki, surrealdb-core under wasm) — each residual `ring` edge in
`cargo tree -i ring` is named and justified in the park. If the
`--all-features` tree exposes an optional-feature edge beyond the flip
table, that edge joins the flip (same treatment) or is justified in the
park with the dependency's own feature facts.

`xtask` also gains the mission's HTTPS smoke check as evidence for the
seam-install path. The smoke NEVER installs in the test (that would pass
even if `xtask::main` omitted the install, and would violate the install
rule): it spawns the real compiled `xtask` binary
(`env!("CARGO_BIN_EXE_xtask")`) in a child process running an
HTTPS-touching subcommand (`lint-bridge-versions --check-releases`, the same
endpoint the lint-bridge-releases gate already uses) and asserts exit
success — the install under test is the one inside `xtask::main`. The test
is marked `#[ignore = "requires network: live TLS handshake proof"]`
(legal — `scripts/` is excluded from the lint-ignore scan); the mission
runs it once as park evidence, and a networked CI job can adopt it. The
subcommand is `lint-bridge-versions --check-releases`
(`scripts/xtask/src/main.rs` `LintBridgeVersions`, ci.yml:506 — the same
endpoint `lint-bridge-releases` uses).

### Call-site migration (workspace-wide, both namespaces, one atomic flip)

The mission order's 55 `rustls::crypto::ring` sites (crates/, 30 files)
plus the aws-lc-naming sites (8 in 4 files: camel-http `tls.rs`,
`tls_harness.rs`, `lib_tests.rs:11208`, grpc producer test module;
`tls_source.rs` itself names ring and is already inside the 55) and the
camel-test helper's ~301 call sites are divided
by the taxonomy in the Approach section: constructions and library stock
builders migrate in pre-flip tasks (each tree compiles, each lane green);
every install that guards a dependency-owned stock builder is deleted in
the flip task together with the feature changes — the flip and the
call-site move are one commit (mission order deliverable 3). Specifics
the reviewer loop established:

- camel-jms's five `component.rs` sites and `bridge_client_test.rs` are
  INSTALL lines feeding `camel-bridge` mTLS stock builders — flip-task
  deletions, not constructions.
- camel-ws's seven `lib.rs` sites and `wss_tls_test.rs:92` are installs
  feeding `lib.rs:2342` (stock builder → migrates pre-flip) and the
  tokio-tungstenite stock connector — deletions at the flip.
- camel-platform-kubernetes sites are installs feeding kube-client stock
  builders; `platform_service.rs:18-20` is `pub fn ensure_rustls_provider()`
  (install at ~572 via `try_default`), re-exported from the crate lib and
  called by camel-test's `kubernetes_test.rs` and
  `master_kubernetes_test.rs` — the wrapper, re-export and both callers
  are deleted at the flip.
- camel-cli's `compiled_asset_roundtrip_test.rs:479` is a harness-child
  install whose own comment documents the panic — deletion at the flip
  (the binary `main.rs` switch is pre-flip-safe).
- camel-test's `tests/support/mod.rs:184 install_crypto_provider()` has
  ~301 call sites in 45 files — the helper and its call sites are removed
  at the flip in one mechanical sweep.
- camel-mail, camel-mqtt, camel-xj, camel-xslt installs (test files AND
  the xj/xslt src producer installs) may go pre-flip: their TLS consumers
  resolve providers explicitly (lettre by feature, rumqttc by exclusive
  backend feature, our own builders via the seam).
- `camel-fake-bridge` gains `camel-component-api.workspace = true` (its
  contender fixture counterpart already carries the path dep). There is no
  local-seam fallback: ADR-0106 §3 mandates exactly one seam.
- The SMTP producer path builds `lettre::TlsParameters` — lettre resolves
  the provider itself (its `aws-lc-rs` feature, honoring an installed
  process default). We do not wrap dependency-owned TLS builders — the
  seam complements `ServerTlsSource`, it does not replace lettre's
  internals.
- Post-flip, tests that explicitly build a config go through the seam;
  ordinary tests rely on the single enabled provider feature. rustls
  stock builders lazily install the feature default
  (`src/crypto/mod.rs:238-257`), so the seam's semantics-test runner and
  the no-default proofs avoid stock builders to keep the process default
  unset.
- `crates/components/camel-mail/tests/tls_stack.rs` asserts the OLD
  ring-only posture; it inverts at the flip, in the same change-set as the
  manifest state it inspects (an `#[ignore]` placeholder would violate the
  closed ignore vocabulary).

### Handshake proof details (probe 1: PASSED 2026-12-10)

Probed on rustls 0.23.47 + aws-lc-rs 1.18.1 in this worktree before spec
blessing (probe log: `/home/shared/tmp/tls-provider-seam/probe/`, code copy
`probe-tls_provider.rs`):

- In-memory handshake: `ClientConnection` + `ServerConnection` driven by a
  `write_tls`/`read_tls`/`process_new_packets` pump — no tokio, no sockets,
  no ports; runs in any lane.
- `SupportedKxGroup::name()` returns the `NamedGroup` enum: assert via
  `format!("{:?}", g.name())`.
- Client side uses `dangerous()` with an accept-all `ServerCertVerifier`
  wired to the provider's own `signature_verification_algorithms`; server
  presents a static embedded P-256 self-signed PEM pair (856 B). No rcgen
  dev-dep needed.
- Results: PQ handshake (both configs resolved through the seam resolver,
  NO process default installed) negotiates `X25519MLKEM768` on BOTH sides;
  classical-only server (`kx_groups = [aws_lc_rs::kx_group::X25519]`)
  completes over `X25519` (final test asserts completion and the group on
  both peers).
- ureq probe (round-2 blocker): xtask flipped to providerless ureq +
  camel-component-api dep in a throwaway worktree edit — isolated process
  WITHOUT install panics exactly at ureq's `ring_if_enabled`
  ("No CryptoProvider for Rustls…"); WITH `install_process_default()` a
  webpki-roots-verified `GET https://crates.io/api/v1/summary` succeeds.
  Probe code copy: `/home/shared/tmp/tls-provider-seam/probe/`.
- The proof stays as `#[cfg(test)]` unit tests inside `tls_provider.rs`:
  the classical-only provider construction must name
  `rustls::crypto::aws_lc_rs`, and the ADR forbids that outside the seam.
  The tests build configs via the seam resolver without installing, so an
  embedding process's provider is not overridden. The camel-component-api
  lane (`cargo test -p camel-component-api`) runs it.

## Affected crates

- camel-component-api: new `tls_provider` module (+ handshake and
  isolated-process semantics tests).
- camel-http: `fallback_crypto_provider` + `tls_harness` delegate to the
  seam.
- camel-mail (incl. tests/tls_stack.rs inversion), camel-jms, camel-mqtt,
  camel-ws, camel-xj, camel-xslt, camel-rabbitmq, camel-component-mcp,
  camel-component-grpc (incl. producer install removal),
  camel-platform-kubernetes, camel-sql (sqlx feature), camel-cli,
  camel-fake-bridge (+camel-component-api dep), camel-test, camel-bench,
  camel-integration-test, camel-builder/camel-core/camel-dsl/camel-processor
  (only if their dev/test code names a provider — swept), xtask (ureq
  features), benchmarks/contenders fixture.
- Workspace manifests: the flip table above.

## Architecture boundaries

The seam is a Components-layer shared module (camel-component-api already
owns shared TLS plumbing: `tls_source.rs`). No Runtime/DSL/Services/Language
crate learns about crypto providers; they keep depending on the seam through
camel-component-api. `camel-api` (the wasm-portable kernel) gains no rustls
edge — verified today: no rustls/ring/aws-lc crate on either
`--target wasm32-wasip2` or `--target wasm32-unknown-unknown` camel-api
tree, and the mission-696 no-JS count (`--target wasm32-wasip2 |
grep -cE 'web-time|gloo|js-sys|wasm-bindgen'`) is 0; all three must stay
unchanged. (unknown-unknown's getrandom-JS entropy edges are mission 696's
tracked concern, out of scope here.) Contracts are unchanged: no new public
enum/error type outside the seam module.

## Alternatives considered

- Keep ring, suppress the deprecation with `#[allow(deprecated)]`: rejected
  by ADR-0106 — loses post-quantum key exchange and every future bump still
  fights the lint.
- Move `camel-http`'s `fallback_crypto_provider` into the seam and make
  camel-http the seam's home: rejected — camel-http is an HTTP component,
  not the shared component crate; grpc/mail/mqtt/ws/xslt/kubernetes would
  grow an HTTP dependency to reach TLS.
- One `#[allow]` per call site instead of a `disallowed-methods` rule:
  rejected by ADR-0106 §3 — 55 scattered allowances are unreviewable; the
  rule makes the seam the only legal construction point and keeps the
  expect count at exactly one file.
- A fake-bridge-local seam over tokio-rustls features: rejected — ADR-0106
  §3 mandates one seam; the bridge takes the camel-component-api dep.
- Selecting ureq `native-tls` in xtask instead of providerless rustls:
  rejected — native-tls needs an ADR (ADR-0106 §5); `rustls-no-provider`
  is in-policy.
- Splitting the flip from the call-site move: impossible — removing the ring
  features breaks compilation of every ring-naming site, so the change is
  atomic by construction.
