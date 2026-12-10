# Tasks: tls-provider-seam

<!--
Single-phase change (no ## Phase N headings; design.md has no ## Phases
section). ORDERING INVARIANT (corrected after plan-gate round 1): pre-flip
tasks (1.1-1.7) perform only work that keeps the two-provider tree healthy
— provider CONSTRUCTIONS to the seam, library STOCK BUILDERS to the seam,
binary MAINS to install_process_default, dependency additions, docs — and
may delete installs ONLY where the TLS consumers resolve providers
explicitly (mail, mqtt, xj, xslt, and the mcp test installs after the same
task migrates their builders). NO install guarding a dependency-owned
stock builder is deleted pre-flip: under the two-provider tree, rustls
stock builders (tonic, tokio-tungstenite, kube-client, camel-bridge,
axum-server) panic without a process default (reproduced:
crypto/mod.rs:249, exit 101). Task 1.8 is ATOMIC: the manifest flip, every
remaining install deletion, the clippy disallowed-methods rule + the seam
expects, the tls_stack inversion, and the proof battery land together.
Blessed spec sha256:c5d24df43cd01e18c797109d3fcc5f762b1058a9abd8cf6447682
6c0be2cda2d.
-->

## Seam and shared crates (pre-flip: safe work only)

### Task 1.1: The provider seam module, its tests, and the component-api/http construction migration

**Files:**
- `crates/components/camel-component-api/src/tls_provider.rs` (new)
- `crates/components/camel-component-api/src/lib.rs` (modified — add `pub mod tls_provider;` alphabetically before `pub mod tls_source;`)
- `crates/components/camel-component-api/src/tls_source.rs` (modified)
- `crates/components/camel-http/src/tls.rs` (modified)
- `crates/components/camel-http/src/tls_harness.rs` (modified)
- `crates/components/camel-http/src/lib.rs` (modified — stock builder `load_tls_config` at ~1698)
- `crates/components/camel-http/src/lib_tests.rs` (modified — ONE construction site, ~11208; the four install sites ~3865/9624/9641/9723 are NOT touched here — they guard stock builders and are deleted in task 1.8)
- `crates/components/camel-http/src/sse_tests.rs` (modified — 1 fallback construction, ~1291-1293)

**Steps:**
1. Create `tls_provider.rs` with exactly two public functions (blessed NEW symbols — do not rename):
   - `pub fn crypto_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider>` — `rustls::crypto::CryptoProvider::get_default().cloned().unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()))`. Doc comment: pure resolver, never installs, promoted from camel-http `fallback_crypto_provider` (ADR-0106 §3).
   - `pub fn install_process_default() -> Result<(), Arc<rustls::crypto::CryptoProvider>>` — clone the resolved provider, call `install_default()`; on `Err` return `Err(CryptoProvider::get_default().cloned().unwrap_or(candidate))` (rustls 0.23.47 `OnceLock::set` yields the REJECTED CANDIDATE, not the winner — the seam reads the winner back). Doc comment: binary entry points only; `Ok(())` only when the seam wins the first install; never replaces, never panics (ADR-0106 §3).
   - Do NOT add `#[expect]` attributes in this task (the `clippy.toml` rule that fulfills them lands in task 1.8; a bare expect is an unfulfilled-lint-expectation error under `-D warnings`).
2. `tls_source.rs`: replace `Arc::new(rustls::crypto::ring::default_provider())` with `camel_component_api::tls_provider::crypto_provider()`; update the comment to the seam posture.
3. `camel-http/src/tls.rs`: `fallback_crypto_provider()` delegates to `crypto_provider()`; delete the local aws-lc-rs construction; update doc comments (the "camel-cli installs ring" wording) to the seam posture.
4. `camel-http/src/tls_harness.rs`: same delegation at the `unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()))` site (~191).
5. `camel-http/src/lib.rs`: route `load_tls_config`'s stock `ServerConfig::builder()` (~1698) through `ServerConfig::builder_with_provider(camel_component_api::tls_provider::crypto_provider())` + `with_safe_default_protocol_versions()` (spec: libraries build EVERY config through the seam). With installs still present the seam returns the installed provider — behavior identical.
6. `camel-http/src/lib_tests.rs`: route the ~11208 construction (`Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider())`, already a `builder_with_provider` shape) through the seam. LEAVE the four `install_default()` lines (~3865, ~9624, ~9641, ~9723) untouched — they are deleted in task 1.8.
7. `camel-http/src/sse_tests.rs`: route the ~1291-1293 fallback construction through the seam.
8. Write the `#[cfg(test)] mod tests` inside `tls_provider.rs`: the handshake proof (reuse the probe pump/verifier/PEM pair from `/home/shared/tmp/tls-provider-seam/probe/probe-tls_provider.rs`) plus the isolated-process semantics harness. The test module's `#[expect]` ALSO waits for task 1.8. Child processes: re-invoke `std::env::current_exe()` with `--exact <child_test_name>` and env flag `CAMEL_SEAM_SEMANTICS_CHILD=<mode>`; the child never calls a stock `ClientConfig::builder()`/`ServerConfig::builder()` (lazy feature-default install; `src/crypto/mod.rs:238-257`).

**Tests:** (in `tls_provider.rs`, `#[cfg(test)]`)
- `pq_handshake_negotiates_x25519mlkem768`: setup — FIRST `assert!(rustls::crypto::CryptoProvider::get_default().is_none())`, then client+server configs via `builder_with_provider(crypto_provider())`, `AcceptAll` verifier wired to the provider's `signature_verification_algorithms`, server presents the embedded 856 B P-256 PEM pair → action — pump the in-memory handshake (`write_tls`/`read_tls`/`process_new_packets`) → assert — BOTH peers report `format!("{:?}", negotiated_key_exchange_group().name()) == "X25519MLKEM768"` and `!is_handshaking()`.
- `classical_only_server_negotiates_x25519`: setup — server provider = clone of resolved provider with `kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519]` (allowed: seam file), client via seam → action — pump → assert — handshake completes, BOTH peers report `"X25519"`.
- `semantics_install_once_ok_then_err` (child `install-once`): fresh child → `install_process_default()` twice → assert — first `Ok(())`, second `Err(arc)` with `Arc::ptr_eq` between the payload and `CryptoProvider::get_default().unwrap()`.
- `semantics_resolver_returns_installed_default` (child `resolver-after-install`): child installs via seam → resolve → assert — `Arc::ptr_eq(resolved, CryptoProvider::get_default().unwrap())`.
- `semantics_resolver_without_install_leaves_default_unset` (child `resolver-before-install`): fresh child resolves → assert — `CryptoProvider::get_default().is_none()` (no stock builders in the child path).
- `semantics_preinstalled_foreign_winner_is_not_replaced` (child `preinstall-winner`): child builds a distinguishable provider directly (`Arc::new(rustls::crypto::aws_lc_rs::default_provider())`), installs it via the raw rustls API inside the child, takes `CryptoProvider::get_default().unwrap()` as the reference → seam resolver + seam installer → assert — resolver result, installer `Err` payload, and `get_default()` are all `Arc::ptr_eq` to that reference.
- `command`: `cargo test -p camel-component-api tls_provider` → expected — RED before step 1, GREEN after.

**Acceptance:**
- `cargo test -p camel-component-api` passes; `cargo test -p camel-component-http` passes (its four lib_tests installs keep the TLS tests fed — untouched)
- `cargo clippy -p camel-component-api -p camel-component-http --all-targets -- -D warnings` exits 0 (NO disallowed-methods rule exists yet; the surviving ring/aws-lc names in camel-http test code and other crates are untouched)
- `cargo fmt --check` exits 0

- [x] 1.1

## Consumer crates with explicit resolution (pre-flip: constructions + deletable installs)

### Task 1.2: camel-mail and camel-mqtt (consumers resolve providers explicitly)

**Files:**
- `crates/components/camel-mail/src/tls.rs` (modified — 1 builder site, ~43)
- `crates/components/camel-mail/tests/imap_protocol.rs` (modified — 2 sites)
- `crates/components/camel-mail/tests/mailpit_tier.rs` (modified — 1 site)
- `crates/components/camel-mail/tests/smtp_tls.rs` (modified — 1 site)
- `crates/components/camel-mail/tests/support/tls_fixture.rs` (modified — 1 site)
- `crates/components/camel-mqtt/src/tls.rs` (modified — 1 install site in the `#[cfg(feature = "tls")]` test at ~38)

**Steps:**
1. `camel-mail/src/tls.rs`: replace `rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))` with `builder_with_provider(camel_component_api::tls_provider::crypto_provider())`; update the doc comment to the seam posture (IMAP through the seam; ADR-0106 §6).
2. camel-mail test files: delete install lines; route any config construction through `crypto_provider()`. Safe pre-flip: lettre resolves by its own feature; the IMAP path is our builder; the test servers use explicit configs.
3. `camel-mqtt/src/tls.rs`: delete the `install_default()` line and its comment — rumqttc resolves aws-lc by exclusive backend feature (verified source).
4. Do NOT touch `tests/tls_stack.rs` (old ring-posture assertions stay green until 1.8 inverts them; an `#[ignore]` placeholder would violate the closed ignore vocabulary).

**Tests:**
- `cargo test -p camel-component-mail --lib` → expected — GREEN.
- `cargo test -p camel-component-mail --test imap_protocol --test smtp_tls` → expected — GREEN.
- `cargo test -p camel-component-mail --test tls_stack` → expected — still GREEN (no inspected manifest surface changed).
- `cargo test -p camel-component-mqtt` → expected — GREEN.

**Acceptance:**
- `cargo clippy -p camel-component-mail -p camel-component-mqtt --all-targets -- -D warnings` exits 0
- `grep -rc 'rustls::crypto::ring' crates/components/camel-mail crates/components/camel-mqtt -r --include='*.rs'` = 0
- `cargo fmt --check` exits 0

- [x] 1.2

### Task 1.3: camel-xj and camel-xslt — SUPERSEDED by task 1.8 (erratum)

**Files:**
- none in this task (see erratum)

**Steps:**
1. ERRATUM (execution-discovered, apply-time evidence): the tree census classed the three producer sites as guarding "explicitly-resolving consumers" — falsified at apply time. `camel-xj/src/producer.rs:144`, `camel-xslt/src/producer.rs:603`, `camel-xslt/src/producer.rs:644`, and `camel-xslt/tests/xslt_reconnect_reseeds.rs:87` are installs that guard **camel-bridge**'s stock builder: `crates/services/camel-bridge/src/channel.rs:16-24` builds a tonic `ClientTlsConfig` unconditionally over `https://127.0.0.1:{port}`, and tonic's `TlsConnector::new` uses the stock `ClientConfig::builder()` — panic under the two-provider tree without a process default (worker evidence: `cargo test -p camel-xj` exit 101, backtrace `crypto/mod.rs:249 → TlsConnector::new → connect_channel → XjBridgeRuntime::start_bridge_process`; causality confirmed by revert: both suites green with the installs present). tonic's `ClientTlsConfig` exposes no provider injection, so no in-scope construction routing exists.
2. The four deletions are OWNED BY task 1.8's sweep (added to its Files list there) — post-flip the single enabled provider resolves from crate features and the installs become genuinely deletable.

**Tests:**
- `cargo test -p camel-xj` → GREEN (installs present, task reverted clean).
- `cargo test -p camel-xslt` → GREEN (installs present).

**Acceptance:**
- Both suites green with the tree unchanged by this task; the deletions complete inside task 1.8 (its per-group `cargo check` + proof battery cover them).

- [x] 1.3

### Task 1.4: camel-ws, camel-component-mcp, camel-rabbitmq constructions, stock builders, and mcp test installs

**Files:**
- `crates/components/camel-ws/src/lib.rs` (modified — ONLY the stock builder at ~2342; the 7 installs are task 1.8)
- `crates/components/camel-ws/tests/wss_tls_test.rs` (modified — construction at ~42)
- `crates/components/camel-ws/src/client_consumer_tests.rs` (modified — constructions at ~1093 and ~1113)
- `crates/components/camel-component-mcp/src/registry.rs` (modified — stock builder at ~895)
- `crates/components/camel-component-mcp/tests/server_consumer_test.rs` (modified — stock builder at ~452 AND install at ~401)
- `crates/components/camel-component-mcp/tests/server_registry_test.rs` (modified — INSTALL at ~200, delete)
- `crates/components/camel-rabbitmq/tests/tls_harness.rs` (modified — 1 construction site)

**Steps:**
1. `camel-ws/src/lib.rs:2342`: route the stock `ClientConfig::builder()` through `ClientConfig::builder_with_provider(camel_component_api::tls_provider::crypto_provider())` + `with_safe_default_protocol_versions()`. The seven installs in the same file are NOT touched (task 1.8).
2. `camel-ws/tests/wss_tls_test.rs:42` and `client_consumer_tests.rs:1093, 1113`: constructions `builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))` → `builder_with_provider(crypto_provider())` (safe pre-flip: with installs present the seam resolves the installed provider).
3. `camel-component-mcp/src/registry.rs:895`: stock builder → seam routing (same shape as step 1).
4. `server_consumer_test.rs:452`: stock builder → seam routing.
5. `server_consumer_test.rs:401` and `server_registry_test.rs:200`: both are `let _ = rustls::crypto::ring::default_provider().install_default();` — DELETE both (safe now: the two builder sites in the same crate migrated to the seam in this task, so the mcp tests no longer need a process default).
6. `camel-rabbitmq/tests/tls_harness.rs`: construction → `crypto_provider()` (the harness builds explicit server configs; lapin resolves by its own feature).

**Tests:**
- `cargo test -p camel-component-ws` → expected — GREEN.
- `cargo test -p camel-component-mcp` → expected — GREEN.
- `cargo test -p camel-component-rabbitmq --lib` → expected — GREEN (rabbitmq's tests/ needs containers — CI/docker).

**Acceptance:**
- `cargo clippy -p camel-component-ws -p camel-component-mcp -p camel-component-rabbitmq --all-targets -- -D warnings` exits 0 (surviving camel-ws installs predate the rule — none exists yet)
- `grep -rc 'rustls::crypto::ring' crates/components/camel-ws crates/components/camel-component-mcp crates/components/camel-rabbitmq -r --include='*.rs'` counts: camel-component-mcp = 0, camel-rabbitmq = 0; camel-ws retains the 8 install lines (lib.rs ×7, wss_tls_test.rs:92 — deleted in 1.8), expected
- `cargo fmt --check` exits 0

- [x] 1.4

## Binary mains (pre-flip safe: fresh process, seam installs aws-lc-rs explicitly)

### Task 1.5: Binary mains onto the seam installer

**Files:**
- `crates/camel-cli/src/main.rs` (modified — install at ~170)
- `crates/camel-fake-bridge/src/main.rs` (modified — install at ~129)
- `crates/camel-fake-bridge/Cargo.toml` (modified — add `camel-component-api.workspace = true`)
- `crates/camel-test/src/bin/jms_crash_probe.rs` (modified — install at ~75)
- `crates/camel-bench/benches/xml_bridge_decompose.rs` (modified — install at ~88)
- `benchmarks/contenders/rust-camel-lib/src/scenarios/xsd-validation-bridge.rs` (modified — install at ~50)
- `benchmarks/contenders/rust-camel-lib/src/scenarios/xslt-bridge.rs` (modified — install at ~79)

**Steps:**
1. Each binary entry point: replace `let _ = rustls::crypto::ring::default_provider().install_default();` with `let _ = camel_component_api::tls_provider::install_process_default();` and rewrite the surrounding comment to the ADR-0106 posture (the "dep graph enables both ring and aws-lc-rs" comments become obsolete).
2. `camel-fake-bridge/Cargo.toml`: add `camel-component-api.workspace = true` (the contender fixture already carries the path dep — verify at `benchmarks/contenders/rust-camel-lib/Cargo.toml:60`, do not add a second entry).
3. `camel-cli/tests/compiled_asset_roundtrip_test.rs` is NOT touched here — its harness-child install (~479) guards a stock builder and is deleted in task 1.8.

**Tests:**
- `cargo check -p camel-fake-bridge -p camel-bench --all-targets` → expected — GREEN.
- `cargo check --manifest-path benchmarks/contenders/rust-camel-lib/Cargo.toml --all-targets` → expected — GREEN.

**Acceptance:**
- `cargo clippy -p camel-cli -- -D warnings` exits 0 (the test harness still carries its old install — untouched; the rule does not exist yet)
- `grep -n 'install_default' crates/camel-cli/src/main.rs crates/camel-fake-bridge/src/main.rs crates/camel-test/src/bin/jms_crash_probe.rs crates/camel-bench/benches/xml_bridge_decompose.rs benchmarks/contenders/rust-camel-lib/src/scenarios/xsd-validation-bridge.rs benchmarks/contenders/rust-camel-lib/src/scenarios/xslt-bridge.rs` = 0 hits
- `cargo fmt --check` exits 0

- [x] 1.5

### Task 1.6: xtask — seam dependency, main install, smoke test

**Files:**
- `scripts/xtask/Cargo.toml` (modified — add `camel-component-api.workspace = true`; do NOT touch the `ureq` line in this task)
- `scripts/xtask/src/main.rs` (modified — install in `main` before command dispatch)
- `scripts/xtask/tests/tls_seam_smoke.rs` (new)

**Steps:**
1. Cargo.toml: add `camel-component-api.workspace = true`.
2. `main.rs`: in `fn main()`, before parsing/dispatching subcommands, add `let _ = camel_component_api::tls_provider::install_process_default();` with a one-line ADR-0106 comment (xtask's ureq TLS path needs a process default once the ring feature is gone; the ureq flip is task 1.8).
3. Author `scripts/xtask/tests/tls_seam_smoke.rs`: one `#[ignore = "requires network: live TLS handshake proof"]` test (legal — `scripts/` is excluded from the lint-ignore scan) that spawns the real binary via `std::process::Command::new(env!("CARGO_BIN_EXE_xtask"))` with `["lint-bridge-versions", "--check-releases"]`, captures stderr, and asserts the child did NOT panic on a provider message — stderr contains NEITHER "No CryptoProvider" (ureq `ring_if_enabled`) NOR "Could not automatically determine the process-level CryptoProvider" (rustls `crypto/mod.rs:249-254`) — and reached the HTTP layer (exit success, or stderr showing a documented non-TLS failure such as a GitHub rate limit). The test itself never installs.
4. No other test here: `cargo test -p xtask` must stay green and offline.

**Tests:**
- `cargo test -p xtask` → expected — GREEN (ignored test skipped).
- `cargo check -p xtask --all-targets` → expected — GREEN.

**Acceptance:**
- `cargo clippy -p xtask --all-targets -- -D warnings` exits 0
- `grep -rn 'rustls::crypto::ring' scripts/xtask --include='*.rs'` = 0
- `cargo fmt --check` exits 0

- [x] 1.6

## Docs (pre-flip: prose only)

### Task 1.7: Doc bookkeeping (ADR pointer, CONTEXT-MAP, crate CONTEXT.md)

**Files:**
- `docs/adr/0093-mail-component-posture-and-header-classes.md` (modified — one-line pointer)
- `CONTEXT-MAP.md` (modified — 4 touches)
- `crates/components/camel-mail/CONTEXT.md` (modified)
- `crates/components/camel-rabbitmq/CONTEXT.md` (modified)
- `crates/components/camel-component-api/CONTEXT.md` (modified)
- `crates/components/camel-http/CONTEXT.md` (modified)

**Steps:**
1. ADR-0093: do NOT rewrite the decision. Add above the "IMAP TLS uses rustls with the ring provider" sentence (~47): `> Superseded in part by [ADR-0106](0106-tls-provider-policy.md) (2026-12-09): the TLS provider is the shared seam with aws-lc-rs and post-quantum key exchange; the STARTTLS/implicit-TLS/allowCleartext/caFile posture below is unchanged.`
2. CONTEXT-MAP.md: RabbitMQ entry (~17): "lapin, rustls ring" → "lapin, rustls aws-lc-rs (ADR-0106)". Mail entry (~18): "IMAP pins ring, SMTP follows the process provider" → "IMAP and SMTP resolve TLS through the shared provider seam (aws-lc-rs, ADR-0106)". ADR-0093 index line (~122): append "; TLS provider superseded by ADR-0106 (shared seam, aws-lc-rs)". Insert a new ADR-0106 index line in numeric position after the highest-numbered ADR line, citing the seam + PQ key exchange (camel-component-api, camel-http, tls consumers).
3. Crate CONTEXT.md: camel-mail TLS posture → seam wording (IMAP through the seam, SMTP through lettre's aws-lc-rs feature); camel-rabbitmq TLS transport → lapin `rustls--aws_lc_rs`; camel-component-api → document `tls_provider` (resolver + installer rules); camel-http → `fallback_crypto_provider` delegates to the seam.
4. Do NOT touch `.opencode/*`, `.github/*`, `flake.nix`, or any other ADR.

**Tests:**
- `grep -n 'ADR-0106' docs/adr/0093-mail-component-posture-and-header-classes.md CONTEXT-MAP.md` shows the pointer and index line.

**Acceptance:**
- `cargo xtask lint-context-citations` exits 0
- `grep -rn 'pins ring\|installs ring' CONTEXT-MAP.md` = 0 hits outside the superseded-pointer line
- No non-English prose added

- [x] 1.7

## Flip and proofs (atomic)

### Task 1.8: The feature flip, the install-deletion sweep, the clippy rule, and the proof battery

**Files:**
- `Cargo.toml` (modified — workspace entries: `rustls` drop `features = ["ring"]`; `tokio-rustls` `["ring","tls12"]` → `["aws_lc_rs","tls12"]`; `lapin` `rustls--ring` → `rustls--aws_lc_rs`; `lettre` `"ring"` → `"aws-lc-rs"`; `kube` → `default-features = false, features = ["client","rustls-tls","aws-lc-rs","runtime","derive"]`; `testcontainers` → `default-features = false, features = ["aws-lc-rs"]` — no `blocking` consumer exists in the tree (verified: zero `testcontainers::blocking` uses), do not add it; `testcontainers-modules` → `default-features = false, features = ["aws-lc-rs","kafka","postgres","redis"]`)
- `crates/components/camel-http/src/lib_tests.rs` (modified — delete the four install sites ~3865, ~9624, ~9641, ~9723, deferred from task 1.1)
- `crates/components/camel-sql/Cargo.toml` (modified — `tls = ["sqlx/tls-rustls-aws-lc-rs"]`)
- `crates/components/camel-component-grpc/Cargo.toml` (modified — per-crate `rustls` → `rustls.workspace = true`)
- `crates/components/camel-mqtt/Cargo.toml` (modified — same → `rustls.workspace = true`)
- `crates/platforms/camel-platform-kubernetes/Cargo.toml` (modified — same → `rustls.workspace = true`)
- `crates/camel-fake-bridge/Cargo.toml` (modified — tonic `tls-ring` → `tls-aws-lc`)
- `scripts/xtask/Cargo.toml` (modified — `ureq = "3"` → `ureq = { version = "3", default-features = false, features = ["rustls-no-provider", "rustls-webpki-roots", "gzip"] }`)
- `clippy.toml` (modified — append the `disallowed-methods` table: `rustls::crypto::CryptoProvider::install_default`, `rustls::crypto::ring::default_provider`, `rustls::crypto::aws_lc_rs::default_provider`, each with `reason = "the seam is the only sanctioned provider constructor/installer (ADR-0106 section 3)"`)
- `crates/components/camel-component-api/src/tls_provider.rs` (modified — NOW add `#[expect(clippy::disallowed_methods, reason = "the seam is the sanctioned provider constructor/installer (ADR-0106 section 3)")]` on both public functions and on the test module — the rule is live in this same task)
- `crates/components/camel-jms/src/component.rs` + `crates/components/camel-jms/src/bridge_client_test.rs` (modified — delete all 6 installs, ~4483/4571/4655/4728/4978 and ~1405)
- `crates/components/camel-ws/src/lib.rs` + `crates/components/camel-ws/tests/wss_tls_test.rs` (modified — delete all 8 installs, lib.rs ×7 and ~92)
- `crates/components/camel-component-grpc/tests/integration.rs` + `crates/components/camel-component-grpc/src/producer/mod.rs` (modified — delete the 6 integration installs (~1237/1386/1438/1496/1580/1608) and the producer test-module install (~1340))
- `crates/platforms/camel-platform-kubernetes/src/platform_service.rs` + `src/lib.rs` + `src/readiness_gate.rs` + `tests/wiring_test.rs` (modified — delete BOTH platform_service installs: the one inside `ensure_rustls_provider` (~19, deleting the now-empty wrapper function) and the `try_default` install at ~572; delete the lib.rs:18 re-export of `ensure_rustls_provider`; delete the 5 readiness_gate installs (~84/98/130/152/171) and the wiring_test install (~13))
- `crates/camel-test/tests/kubernetes_test.rs` + `crates/camel-test/tests/master_kubernetes_test.rs` (modified — delete the two `ensure_rustls_provider()` calls (~39 and ~34) AND their `use camel_platform_kubernetes::ensure_rustls_provider;`-style import lines (~15 and ~25 — the use-lines must change with the calls or the compile breaks))
- `crates/camel-cli/tests/compiled_asset_roundtrip_test.rs` (modified — delete the harness-child install at ~479)
- `crates/camel-test/tests/support/mod.rs` (modified — delete `install_crypto_provider()` at ~184-185), `crates/camel-test/tests/support/cxf.rs` (modified — the 2 sites at ~386 and ~628 are ring CONSTRUCTIONS `let provider = Arc::new(rustls::crypto::ring::default_provider());` — route each through `camel_component_api::tls_provider::crypto_provider()`, do NOT delete), `crates/camel-test/tests/business_error_http_test.rs` (modified — 1 install, delete), and every file calling the helper (~301 call sites in ~45 files — one mechanical sweep: delete each call line and resulting unused imports)
- `crates/components/camel-xj/src/producer.rs` + `crates/components/camel-xslt/src/producer.rs` + `crates/components/camel-xslt/tests/xslt_reconnect_reseeds.rs` (modified — delete the 4 guard installs (~144, ~603, ~644, ~87); ERRATUM from task 1.3: these guard camel-bridge's tonic stock builder (`channel.rs:16-24`), so they are flip-time deletions, exactly like the jms/ws/grpc/kubernetes sets)
- Post-flip direct `rustls` dependencies that may become unused in camel-bench, camel-fake-bridge, camel-xj, camel-xslt, camel-component-jms, camel-cli, camel-test: KEEP deliberately — the crates still name rustls types in builder shapes post-migration; a dependency-trim sweep is out of scope (bd follow-up if a future cargo-udeps run flags them)
- `crates/components/camel-mail/tests/tls_stack.rs` (modified — INVERT, same change-set as the manifest state it inspects: (a) no dependency declaration reachable from `camel-mail`'s manifest selects `rustls/ring`, `tokio-rustls/ring`, `lettre/ring`, `lapin/rustls--ring`; (b) the workspace `rustls` entry enables no `ring` feature; (c) the IMAP TLS source (`camel-mail/src/tls.rs`) resolves its provider through `camel_component_api::tls_provider::crypto_provider()` — source-level assertion; (d) failure messages name the offending feature and "ADR-0106". The SMTP conjunct resolves via lettre's `aws-lc-rs` feature — covered by assertion (a) on the lettre edge plus the smtp_tls lane suite)
- Manifest comments naming ring (modified — workspace `lapin` block ~214-220, `lettre` block ~222-226, `tokio-rustls` block ~233-235, `crates/components/camel-mail/Cargo.toml:34`, `crates/components/camel-rabbitmq/Cargo.toml:40-47,67`, and any others from `grep -rn 'ring' --include='Cargo.toml' .` excluding `target/`; plus `docs/src/components/mail.md` §298 — the user-facing guide paragraph "The IMAP side builds its own TLS configuration with the ring provider only… `camel-cli` installs ring at startup", stale on the branch since tasks 1.1/1.5 landed; rewrite to the seam posture: IMAP builds configs through the shared provider seam, SMTP resolves via lettre's aws-lc-rs feature, the binary installs through the seam (ADR-0106))

**Steps:**
1. Apply all manifest feature flips exactly as listed (names verified at LOCKED versions: lapin 4.13.0 → amq-protocol 10.9.0 → tcp-stream 0.34.19 → rustls-connector 0.23.12 `rustls--aws_lc_rs` chain; lettre 0.11.25 `aws-lc-rs`; tonic 0.14.9 `tls-aws-lc`; sqlx 0.9.1 `tls-rustls-aws-lc-rs`; kube 5.2.0 `aws-lc-rs` = `kube-client?/aws-lc-rs`; testcontainers 0.27.3 + modules 0.15.0 `aws-lc-rs`).
2. Rewrite every manifest comment naming ring to the aws-lc-rs posture.
3. Add the `disallowed-methods` table to `clippy.toml` and the three `#[expect]` attributes to `tls_provider.rs` (both functions + test module) — same task, so no unfulfilled expectations.
4. Execute the install-deletion sweep file by file (list above): camel-component-http lib_tests ×4, camel-jms ×6, camel-ws ×8, grpc ×7, kubernetes ×8 (incl. `ensure_rustls_provider` + `try_default` install + lib.rs re-export + 2 camel-test callers with their use-lines), camel-xj/xslt ×4 (camel-bridge guard installs, task-1.3 erratum), camel-cli harness child ×1, camel-test helper + call sites (~301 + business_error 1). After each file group, `cargo check -p <crate> --all-targets` must pass (post-flip, the single enabled provider resolves from features — no install needed anywhere).
5. Invert `tls_stack.rs` per the Files entry.
6. Let cargo regenerate `Cargo.lock` (first `cargo metadata`/`cargo check` after the flips; `git diff Cargo.lock` must show feature/dep-diff lines only — no `version =` bumps for rustls (0.23.47), ureq (3.5.2), no new `-sys` crate).
7. Run the proof battery (record every exit code/output for the park):
   a. `cargo build --workspace`
   b. `cargo test --workspace --lib`
   c. `cargo test -p camel-core --test hexagonal_architecture_boundaries_test`
   d. Tree proofs: `cargo tree -p camel-cli -e features -i rustls | grep -ci ring` = 0; `cargo tree --workspace -e features -i rustls | grep -ci ring` = 0; `cargo tree --workspace --all-features -e features -i rustls | grep -ci ring` = 0; `cargo tree -i ring` — name every residual ring edge with its non-TLS role (rcgen/x509-parser/hickory/quinn/rustls-webpki/surrealdb-core-wasm).
   e. Source proofs: `grep -rn 'rustls::crypto::ring' crates benchmarks scripts/xtask --include='*.rs'` = 0; `grep -rn 'rustls::crypto::aws_lc_rs' crates benchmarks scripts/xtask --include='*.rs'` = 0 outside `camel-component-api/src/tls_provider.rs` and `clippy.toml`; stock-builder proof — `grep -rnE '(ClientConfig|ServerConfig)::builder\(\)' --include='*.rs' crates benchmarks scripts/xtask | grep -vE ':[0-9]+:\s*(///|//!|//)'` = 0 outside the seam file (the comment-only mentions at `tls_source.rs:69`, `tls_harness.rs:187`, `wss_tls_test.rs:89` are excluded by the comment filter; every CODE builder goes through `builder_with_provider`).
   f. Clippy registry command from AGENTS.md QUALITY GATES (all four invocations) with zero new `#[allow]`/`#[expect]` outside the seam file.
   g. Handshake proof: `cargo test -p camel-component-api tls_provider`.
   h. Closure oracle: `cargo test -p camel-cli --test feature_profiles`.
   i. Wasm evidence: `cargo tree -p camel-api --target wasm32-wasip2 --prefix none | grep -cE 'web-time|gloo|js-sys|wasm-bindgen'` = 0; zero rustls/ring/aws-lc crates on both camel-api wasm trees.
   j. Smoke (network, once): `cargo test -p xtask --test tls_seam_smoke -- --ignored` → expected — the child does NOT panic on a provider message: stderr contains neither "No CryptoProvider" (ureq's `ring_if_enabled` panic) nor "Could not automatically determine the process-level CryptoProvider" (rustls `crypto/mod.rs:249-254`), and the output shows the child reached the HTTP layer (exit success, or a documented non-TLS failure such as a GitHub rate-limit/429/403 in stderr).
   k. Mail: `cargo test -p camel-component-mail --test tls_stack` → expected — GREEN with inverted assertions.
   l. `cargo test -p camel-component-api tls_provider` again (single-provider world).
   m. Lane sweep: `TMPDIR=/home/shared/tmp bash scripts/gates-local.sh` → exit 0 required. If Docker exists on this host, run the touched crates' docker lanes with `GATES_LANES=all` (jms, mail greenmail/mailpit, grpc, mqtt, ws, rabbitmq, mcp, xslt, xj, kubernetes, camel-component-http, camel-component-sql via the cli e2e rows, cli, camel-test) and record the report; if not, run without `GATES_LANES` and record the required-infra outcome verbatim in the park (never set `GATES_REQUIRE_INFRA` on a Docker-less machine).

**Tests:**
- The proof battery commands above; each is its own executable spec (exact command + expected output stated).

**Acceptance:**
- Every battery command returns its stated expectation; any failure is fixed in-task or (pre-existing on `main`, verified on a clean main worktree) filed as a bd follow-up and recorded in the park.
- `git diff Cargo.lock`: no version bumps, no new `-sys` crate.
- `openspec validate tls-provider-seam --type change --json` passes.

- [x] 1.8
