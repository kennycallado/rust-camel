# Tasks: oidc-allow-internal

Single-phase change (no delivery-phase headings). Design authority:
`design.md` (blessed with the spec); spec delta:
`specs/security/spec.md` ("OIDC JWKS egress policy"). bd: `rc-dyrgt`.

Environment for every command:
- worktree: `/home/shared/rust-camel-worktrees/oidc-allow-internal`
- `CARGO_TARGET_DIR=/home/shared/tmp/oidc-allow-internal/target`
- `TMPDIR=/home/shared/tmp`
- `$IN_NIX_SHELL` is set; if unset, prefix commands with `nix develop -c`.
- Allowed files ONLY: `crates/camel-config/src/config.rs`,
  `crates/camel-config/src/config_tests/security_config_tests.rs`,
  `crates/camel-bundles/src/security_boot.rs`,
  `crates/camel-cli/src/commands/job/job_effective_config_tests.rs`
  (struct initializer only), `docs/src/configuration/schema.md`, and the
  openspec change dir. No Cargo.toml, CI, flake, ADR, or other crate/doc
  edits.
- Cumulative scope check (run after each task): every path from
  `git diff --name-only 7e4fd6dc1` (mission base; never `HEAD`, so it stays
  cumulative after commits) plus `git ls-files --others --exclude-standard`
  must be inside the allowlist above. For
  `crates/camel-cli/src/commands/job/job_effective_config_tests.rs`,
  `git diff 7e4fd6dc1 -- crates/camel-cli/src/commands/job/job_effective_config_tests.rs`
  must show only the added `allow_internal: false,` line inside the
  `OidcSecurityConfig` literal.

## camel-config

### Task 1.1: Add `OidcSecurityConfig.allow_internal` field, Debug field, parse/debug tests, and camel-cli literal

**Files:**
- `crates/camel-config/src/config.rs` (modified)
- `crates/camel-config/src/config_tests/security_config_tests.rs` (modified)
- `crates/camel-cli/src/commands/job/job_effective_config_tests.rs` (modified — one struct initializer only)

**Steps:**
1. **Red checkpoint (runtime, no compile error).** In
   `crates/camel-config/src/config_tests/security_config_tests.rs`, first add
   only `oidc_allow_internal_true_parses` in its parse-only form (no access to
   the new field):
   ```rust
   #[test]
   fn oidc_allow_internal_true_parses() {
       let toml_str = r#"
   [security.oidc]
   issuer = "https://issuer.example.com"
   jwks_uri = "https://issuer.example.com/certs"
   allow_internal = true
   "#;
       let config: CamelConfig =
           toml::from_str(toml_str).expect("config parses with allow_internal");
       assert!(config.security.oidc.is_some());
   }
   ```
   Run
   `CARGO_TARGET_DIR=/home/shared/tmp/oidc-allow-internal/target TMPDIR=/home/shared/tmp cargo test -p camel-config --lib security_config_tests::oidc_allow_internal_true_parses`
   and record RED: `toml::from_str` fails with an unknown-field error for
   `allow_internal` because `OidcSecurityConfig` has `deny_unknown_fields`.
2. In `OidcSecurityConfig` (`crates/camel-config/src/config.rs`, ~line 1636),
   after `introspection_endpoint`, add:
   ```rust
   /// Allow internal/private/loopback addresses and HTTP. Default: false.
   /// Set to true only for local development.
   #[serde(default)]
   pub allow_internal: bool,
   ```
3. In `impl fmt::Debug for OidcSecurityConfig` (~line 1653), add
   `.field("allow_internal", &self.allow_internal)` before `.finish()`.
   Leave the `client_secret` redaction arm unchanged.
4. In `crates/camel-cli/src/commands/job/job_effective_config_tests.rs`
   (~line 78), add `allow_internal: false,` to the `OidcSecurityConfig`
   literal; change nothing else in that file.
5. Extend `oidc_allow_internal_true_parses` to assert
   `config.security.oidc.expect("oidc configured").allow_internal == true`,
   and add `oidc_allow_internal_defaults_false` and
   `oidc_debug_includes_allow_internal_and_redacts_secret` below.

**Tests:**
- `oidc_allow_internal_true_parses`: arrange TOML `[security.oidc]` with
  `issuer`, `jwks_uri`, `allow_internal = true`; act `toml::from_str::<CamelConfig>`;
  assert parse succeeds and `oidc.allow_internal == true`. command:
  `cargo test -p camel-config --lib security_config_tests`; expected RED
  before step 2 (unknown-field error), GREEN after.
- `oidc_allow_internal_defaults_false`: arrange TOML `[security.oidc]` with
  `issuer` and `jwks_uri`, no `allow_internal`; act `toml::from_str`; assert
  `config.security.oidc.expect("oidc configured").allow_internal == false`.
- `oidc_debug_includes_allow_internal_and_redacts_secret`: arrange
  `OidcSecurityConfig { issuer: "https://issuer.example.com".into(), jwks_uri: Some("https://issuer.example.com/certs".into()), audience: Vec::new(), client_id: None, client_secret: Some("super-secret-oidc".into()), token_endpoint: None, introspection_endpoint: None, allow_internal: true }`;
  act `let debug = format!("{oidc:?}");`; assert
  `debug.contains("allow_internal: true")`,
  `debug.contains("[REDACTED]")`, `!debug.contains("super-secret-oidc")`.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/oidc-allow-internal/target TMPDIR=/home/shared/tmp cargo test -p camel-config --lib security_config_tests`

**Acceptance:**
- `cargo test -p camel-config` exits 0.
- `cargo test -p camel-cli --no-default-features --features flavor-regular,exec --no-fail-fast` exits 0 (AGENTS.md camel-cli lane; the touched test literal compiles and runs).
- `cargo clippy -p camel-config --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- Cumulative scope check: every path from `git diff --name-only 7e4fd6dc1`
  plus `git ls-files --others --exclude-standard` is inside the mission
  allowlist; the camel-cli diff is limited to the added
  `allow_internal: false,` line inside the `OidcSecurityConfig` literal
  (`git diff 7e4fd6dc1 -- crates/camel-cli/src/commands/job/job_effective_config_tests.rs`).

- [x] 1.1

## camel-bundles

### Task 1.2: Select OIDC `SsrfPolicy` from `allow_internal` and prove loopback/public/fail-closed behaviour

**Files:**
- `crates/camel-bundles/src/security_boot.rs` (modified)

**Steps:**
1. In the existing test helper `fn oidc_config(...)` (~line 1095), add
   `allow_internal: false,` to the struct literal (keeps the existing OIDC
   tests compiling unchanged now that Task 1.1 added the field).
2. **Red checkpoint (runtime, no missing-symbol compile error).** Add the
   four boot-level tests (`oidc_default_rejects_loopback_http_jwks`,
   `oidc_allow_internal_resolves_loopback_http_jwks`,
   `oidc_allow_internal_still_rejects_public_http`,
   `oidc_allow_internal_prefetch_failure_fails_closed` — specs below) BEFORE
   adding `oidc_ssrf_policy` and BEFORE wiring the policy. They reference no
   new symbol, so the crate compiles. Run
   `CARGO_TARGET_DIR=/home/shared/tmp/oidc-allow-internal/target TMPDIR=/home/shared/tmp cargo test -p camel-bundles --features security --lib security_tests`
   and record RED: `oidc_allow_internal_resolves_loopback_http_jwks` and
   `oidc_allow_internal_prefetch_failure_fails_closed` fail with the
   hardcoded `HTTPS` error instead of the expected opt-in outcome; the
   default and public-HTTP tests already pass (they pin unchanged behaviour).
3. Add the pure helper next to `oidc_authenticator` (gated
   `#[cfg(feature = "security")]`):
   ```rust
   fn oidc_ssrf_policy(
       oidc: &camel_config::config::OidcSecurityConfig,
   ) -> camel_api::SsrfPolicy {
       if oidc.allow_internal {
           camel_api::SsrfPolicy::AllowInternal
       } else {
           camel_api::SsrfPolicy::PublicHttpsOnly
       }
   }
   ```
4. In `resolve_authenticators` (`security_boot.rs` ~line 443), replace the
   hardcoded policy in the OIDC arm:
   ```rust
   if let Some(ref oidc) = security.oidc {
       let binding = oidc_binding(oidc);
       ensure_jwt_binding_complete("oidc", &binding)?;
       let policy = oidc_ssrf_policy(oidc);
       providers.push((
           "oidc".to_string(),
           oidc_authenticator(oidc, &policy).await?,
       ));
       bindings.insert("oidc".to_string(), binding);
   }
   ```
   Do NOT change `oidc_authenticator`'s signature or body.
5. Add `oidc_policy_selection` (pure helper unit test) and re-run the suite.

**Tests:** (inside the existing `security_boot::security_tests` module; the
loopback stub uses the existing dev-dependency harness:
`use camel_component_api::test_support::http::{HttpTestServer, Responder, Response};`,
a JWKS body
`const JWKS_BODY: &str = r#"{"keys":[{"kid":"test-key","kty":"RSA","alg":"RS256","n":"AQAB","e":"AQAB"}]}"#;`,
`HttpTestServer::start(Responder::Fixed(Response::ok(JWKS_BODY))).await.expect("start jwks stub")`
for success and
`Response::with_status(503, "Service Unavailable", "unavailable")` for the
failure stub; end each test with `server.shutdown().await;`. Build configs
by `toml::from_str` over
`format!("[security.oidc]\nissuer = \"https://issuer.example.com\"\njwks_uri = \"http://127.0.0.1:{port}/certs\"\naudience = [\"api\"]\n")`
plus `allow_internal = true\n` where stated.)
- `oidc_default_rejects_loopback_http_jwks`: arrange local JWKS stub +
  TOML with loopback HTTP `jwks_uri` and `audience = ["api"]`, no
  `allow_internal`; act `super::resolve_authenticators(&cfg.security).await`;
  assert `Err(err)` where `matches!(err, CamelError::Config(_))`, the error
  text contains `"HTTPS"` and the rejected
  `format!("http://127.0.0.1:{port}/certs")`, and
  `server.recorded().is_empty()` (zero JWKS HTTP requests).
- `oidc_allow_internal_resolves_loopback_http_jwks`: arrange same stub +
  TOML with `allow_internal = true`; act build the public security compile
  context (registry setup mirroring `multi_provider::native_only_registers_named`:
  `let registry = Arc::new(std::sync::Mutex::new(camel_core::Registry::new())); let _anchor = Arc::clone(&registry); let ctx = super::build_security_compile_context_from_config(&cfg, registry).await.expect("security context builds");`);
  assert `ctx.authenticator_for(Some("oidc")).expect("oidc resolves").is_some()`
  (the provider is registered under `oidc`), and
  `server.recorded().len() == 1` (one JWKS fetch, keys prefetched).
- `oidc_allow_internal_prefetch_failure_fails_closed`: arrange a loopback
  stub returning `Response::with_status(503, "Service Unavailable", "unavailable")`
  + TOML with `allow_internal = true`; act `resolve_authenticators`; assert
  `Err(err)` where `matches!(err, CamelError::Config(_))`, the error text
  contains `"OIDC JWKS prefetch failed"` and the `jwks_uri`, and
  `server.recorded().len() == 1` (validation passed; the accepted endpoint
  failed and startup closed).
- `oidc_allow_internal_still_rejects_public_http`: arrange
  `OidcSecurityConfig` literal with
  `jwks_uri: Some("http://93.184.216.34/certs".into())`,
  `audience: vec!["my-client".into()]`, `client_id: Some("my-client".into())`,
  `allow_internal: true`, `client_secret: None`, `token_endpoint: None`,
  `introspection_endpoint: None`, `issuer: "https://issuer.example.com".into()`;
  act `super::oidc_authenticator(&oidc, &camel_api::SsrfPolicy::AllowInternal).await`;
  assert `Err(err)` where `matches!(err, CamelError::Config(_))` and the
  error text contains `"public IP"` and `"HTTP not permitted"`.
- `oidc_policy_selection`: arrange two `OidcSecurityConfig` values (same
  fields, `allow_internal: false` / `true`); act
  `super::oidc_ssrf_policy(&oidc)`; assert `SsrfPolicy::PublicHttpsOnly`
  for false and `SsrfPolicy::AllowInternal` for true.
- command: `CARGO_TARGET_DIR=/home/shared/tmp/oidc-allow-internal/target TMPDIR=/home/shared/tmp cargo test -p camel-bundles --features security --lib security_tests`
- expected: RED at step 2 for the two opt-in boot tests, GREEN after step
  5 (all five new tests + existing OIDC tests).

**Acceptance:**
- `cargo test -p camel-bundles` exits 0 (default features, without
  `security`).
- `cargo test -p camel-bundles --features security` exits 0.
- `cargo clippy -p camel-bundles --features security --all-targets -- -D warnings` exits 0.
- `cargo fmt --check --all` exits 0.
- Cumulative scope check: every path from `git diff --name-only 7e4fd6dc1`
  plus `git ls-files --others --exclude-standard` is inside the mission
  allowlist; the camel-cli diff is limited to the added
  `allow_internal: false,` line inside the `OidcSecurityConfig` literal.

- [x] 1.2

## docs

### Task 1.3: Document `allow_internal` in the `[security.oidc]` schema table

**Files:**
- `docs/src/configuration/schema.md` (modified)

**Steps:**
1. In the `### [security.oidc]` table (~line 238–248), after the
   `introspection_endpoint` row, add:
   ```markdown
   | `allow_internal` | bool | `false` | Allow internal/private/loopback addresses and HTTP for every OIDC `jwks_uri` request (startup prefetch and runtime refreshes). HTTP is permitted only when all resolved addresses are internal; public HTTP stays rejected. A cleartext JWKS fetch has no transport integrity — set `true` only for local development. See [camel-auth CONTEXT](https://github.com/kennycallado/rust-camel/blob/main/crates/services/camel-auth/CONTEXT.md) for JWKS pinning and [ADR-0081](../adr/0081-uniform-public-cleartext-egress-policy.md) for the public-cleartext boundary. |
   ```
   Follow `docs/AGENTS.md` (concise STE prose; two-source citations; no inline
   code snippets beyond the table field name).

**Tests:** (doc checks; the row assertion is the RED/GREEN proof — it must
fail before step 1 and pass after)
- `schema_oidc_row_present`: arrange `docs/src/configuration/schema.md`;
  act `awk '/^### \[security\.oidc\]/{f=1} /^### \[security\.native\]/{f=0} f' docs/src/configuration/schema.md | grep -F '| `allow_internal` | bool | `false` |'`;
  assert exit 0 (row exists inside the `[security.oidc]` section with the
  exact default `false`). expected: RED before step 1, GREEN after.
- `doc_links`: act `cargo xtask lint-doc-links`; assert exit 0.
- `mdbook_build`: act `mdbook build docs`; assert exit 0.
- `mdbook_test`: act `cd docs && mdbook test`; assert exit 0.
- `context_citations`: act `cargo xtask lint-context-citations`; assert
  exit 0.
- `spec_validation`: act
  `openspec validate oidc-allow-internal --type change --json`; assert
  exit 0 and `summary.totals.failed == 0`.

**Acceptance:**
- `schema_oidc_row_present` command exits 0.
- `cargo xtask lint-doc-links` exits 0.
- `cargo xtask lint-context-citations` exits 0.
- `mdbook build docs` exits 0 and `cd docs && mdbook test` exits 0.
- `openspec validate oidc-allow-internal --type change --json` reports
  `failed: 0`.
- Cumulative scope check: every path from `git diff --name-only 7e4fd6dc1`
  plus `git ls-files --others --exclude-standard` is inside the mission
  allowlist; the camel-cli diff is limited to the added
  `allow_internal: false,` line inside the `OidcSecurityConfig` literal.

- [x] 1.3
