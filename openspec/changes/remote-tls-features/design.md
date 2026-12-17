# Design: remote-tls-features

## Approach

Two feature gates, exactly as bd rc-kbu4x.3 / OD-1 prescribes. No new traits, no
provider API changes, no behaviour change. `default-features = false` goes on the
two workspace entries; member edges inherited via `workspace = true` never carry a
local `default-features` override. EXEMPTION: the path-only self dev-dependency
(`camel-component-api` Cargo.toml:52, `path = "."`) does not inherit the workspace
entry and sets `default-features = false` locally so TLS-off dev builds stay
TLS-off. Consumers opt in explicitly. Feature unification is per build invocation,
so the oracle is resolution plus per-crate builds, not `--workspace` alone.

## Audit table (deliverable 1 — read from real manifests at base `65afca4e9`)

### Gated dependencies

| Crate | Dep | Manifest edge | Gated source surface |
|---|---|---|---|
| camel-auth | reqwest | `features = ["json","form"]` | `http_client.rs` (whole module: `SsrfClientOptions`, `build_ssrf_pinned_client`, `validate_uri`, `tokio::net::lookup_host` at L66); `jwks.rs` `RemoteJwksProvider` (`reqwest::Client` field); `oauth2.rs` `ClientCredentialsProvider` (+`TokenResponse`, `CachedToken`); `introspection.rs` `CachingTokenIntrospector` (`reqwest::Client` field) |
| camel-auth | tokio/net | `tokio features ["sync","time","net"]` | only `http_client.rs:66` — `net` moves into the `remote` feature; `sync`,`time` stay base |
| camel-component-api | rustls | workspace (`0.23`, aws-lc-rs default) | `tls_provider.rs` (whole module: `crypto_provider`, `install_process_default`); `tls_source.rs` `ServerTlsSource` + `build_server_config` |
| camel-component-api | rustls-pemfile | inline `"2"`, becomes `optional = true` | same two files |

Stay UNGATED (reqwest/rustls-free, used by kernel consumers): camel-auth `Jwk`,
`JwksProvider` trait, `TokenProvider` trait (used by `bearer_token_layer` and
`jwt.rs` — production code), `TokenIntrospector` trait, `IntrospectionResult`,
`IntrospectionCacheOptions`, `introspection_auth.rs` (trait wrapper);
camel-component-api `TlsReloadHandler` + `TlsReloadRegistry` (used by camel-core
`runtime_bus.rs:260` and its tests).

### Consumer declarations (all camel-auth consumers + every component-api consumer with gated-symbol usage; the ungated remainder is listed below the table)

| Consumer | camel-auth symbols used | remote? | component-api TLS symbols | tls? |
|---|---|---|---|---|
| camel-builder | ProviderRegistry, TokenAuthenticator | no | none | no |
| camel-core | kernel, bind_gate, registry (registry-only TLS: `runtime_bus.rs`) | no | registry only | no |
| camel-dsl | permission*, AuthError | no | none | no |
| camel-processor | kernel, native_auth | no | none | no |
| camel-cli | **no direct normal auth edge today** — `camel-auth.workspace = true` is test-only under `[dev-dependencies]` (L128–138). PROMOTE to a non-optional normal edge `camel-auth = { workspace = true, features = ["remote"] }` so every shipped flavor (incl. flavor-slim, which has no `security`) keeps the reqwest edge its baseline closure had | **remote** (on the promoted normal edge) | `install_process_default` (main.rs:170) | **tls** (on the normal component-api edge) |
| camel-fake-bridge | — | — | `install_process_default` | **tls** |
| camel-bench (L25 entry) | — | — | `install_process_default` (benches/xml_bridge_decompose.rs) | **tls** (on that entry) |
| camel-test | lib: ungated; tests: `oauth2::ClientCredentialsProvider` (tests/bearer_token_producer_test.rs) | **remote** | `install_process_default` (bin), `crypto_provider` (tests/support/cxf.rs) | **tls** |
| camel-bundles | `security_boot.rs` builds RemoteJwksProvider/CachingTokenIntrospector/etc.; optional dep activated by `security` | **remote** (on the optional dep) | none | no |
| camel-component-grpc | `oauth2::TokenProvider` — the ungated TRAIT only (`config.rs:7`); zero gated-symbol usage (verified) | no | `ServerTlsSource` | **tls** |
| camel-component-keycloak | `http_client::*`, `CachingTokenIntrospector`, `IntrospectionAuthenticator` | **remote** | none | no |
| camel-component-wasm | ungated only (kernel, native_auth, permission*) | no | none | no |
| camel-component-mcp | ungated only | no | `crypto_provider` (registry.rs:898) | **tls** |
| camel-component-http (camel-http) | direct camel-auth dep (L19), ungated symbols: bearer_token_layer, credential_source, kernel_authenticate | no | `ServerTlsSource`, `crypto_provider` | **tls** |
| camel-component-mail | — | — | `crypto_provider` (tls.rs) | **tls** |
| camel-component-ws | ungated only | no | `ServerTlsSource`, `crypto_provider` | **tls** |
| camel-component-rabbitmq (dev) | — | — | `crypto_provider` (tests/tls_harness.rs) | **tls** (dev) |
| scripts/xtask | no camel-auth dep | no | `tls_provider::install_process_default` UNCONDITIONAL (src/main.rs:359); component-api dep at Cargo.toml:11 | **tls** |
| camel-component-cxf | no camel-auth dep | no | none (own tonic/rustls stack) | no |
| camel-component-api | ungated symbols only (CredentialSource, ProviderRegistry, TokenAuthenticator) | no | owns the surface | no (self) |
| benchmarks/contenders/rust-camel-lib | no camel-auth dep | no | `install_process_default` (scenarios/xsd-validation-bridge.rs:50, xslt-bridge.rs:79) | no edit — its component-api edge is PATH-ONLY (`{ path = "..." }`, defaults retained), not the workspace entry, so `tls` stays on for this member |
| camel-config, camel-lint, camel-integration-test, camel-bridge (dev), camel-platform-kubernetes (dev), seda, stream, template, timer, validator, xj, xslt, exec, llm, api-side | ungated/none | no | none | no |
| examples (security-keycloak, security-wasm-policy, credential-sources, rest-crud, others) | native_auth, RolePolicy | no | none | no |

Corrections vs the bd consumer list: camel-component-mcp and camel-component-ws
need NO remote (ungated symbols only); camel-component-grpc needs NO remote
(it uses only the ungated `oauth2::TokenProvider` trait); camel-component-cxf
needs NO tls (its TLS is its own tonic/rustls stack); keycloak needs NO tls;
camel-component-wasm (missed by the bd list) is a camel-auth consumer but needs
NO remote. camel-cli's camel-auth edge is dev-only today and is promoted to a
normal `remote` edge; scripts/xtask (missed by every prior list) needs `tls`
or `cargo xtask` stops compiling. AGENTS.md lane rows for camel-auth (L218) and
camel-component-keycloak (L309) already exist (bd AC6 is stale).

### Ungated remainder (symbol-audited: zero gated references; no manifest edit)

component-api-only consumers with no TLS-surface references, verified by symbol
grep over their full source trees: camel-config (dev), camel-lint (dev),
camel-integration-test, camel-bridge (dev), camel-platform-kubernetes (dev),
camel-component-{seda, stream, template, timer, validator, xj, xslt, exec, llm,
surrealdb, container, controlbus, cron, direct, file, jms, kafka, log, mock,
mqtt, opensearch, redis, sql}, camel-master, and the examples workspace
(examples/{auto-restart, custom-component-bundle, exec-example, file-streaming,
http-streaming, llm-example, master-leader, master-leader-yaml, mcp-example,
showcase, sql-datasource-example, surrealdb-example, wasm-example,
wasm-streaming-plugin, xj-example, xslt-example}). None of the newly added
crates depends on camel-auth (manifest-verified). Their `--all-targets`
compiles under the no-default component-api edge are proven by the per-crate
check task; any that fails exposes an audit miss and stops the task.

AUTHORITATIVE DERIVATION for the per-crate check task: the consumer list is
mechanically derived from cargo metadata, never from this prose —

```
cargo metadata --format-version 1 --no-deps | jq -r '.packages[] | select([.dependencies[].name] | any(.=="camel-auth" or .=="camel-component-api")) | .name' | grep -vxE 'camel-auth|camel-component-api' | LC_ALL=C sort -u
```

(covers all dependency kinds, xtask and crates/platforms/, no path globs). The
derived list is saved as the task's evidence file and every derived package gets
`cargo check -p <pkg> --all-targets`. The prose inventory above is non-normative
evidence.

### Golden contract: mechanical edit + fresh-tree proof (two separate checks)

The committed fixture's version rows are already stale versus the live locked
tree (`rand`, `rmcp`, `rmcp-macros`, `serde`, `serde_core`, `serde_derive`) —
harmless, because `feature_profiles.rs::default_closure_matches_golden`
canonicalizes versions to `v*` on BOTH sides (rc-2eal2) and filters the
`lang-*` feature edges bilaterally. Therefore:

1. **Fixture edit**: mechanically substitute exactly two lines in the tracked
   `crates/camel-cli/tests/fixtures/default-deptree.txt` (`camel-auth feature
   "default"` -> `camel-auth feature "remote"`, `camel-component-api feature
   "default"` -> `camel-component-api feature "tls"`). NO regeneration — the
   order's "without regenerating any fixture" holds literally; the golden test
   must pass on the edited fixture with its existing filters.
2. **Fresh-tree proof**: before/after normalized, VERSION-SENSITIVE
   `cargo tree -p camel-cli -e features,no-dev --locked --prefix none` captures
   for default, flavor-slim, flavor-regular+exec and flavor-full must differ by
   exactly the two feature-line substitutions — no version bumps, no package
   changes. Baselines already captured under `/home/shared/tmp/remote-tls-features/baseline/`.
   Version parity is required for THIS migration only, not a permanent freeze.

## Affected crates

- camel-auth: feature `remote`, cfg markers, tokio `net` moved into the feature.
  cfg detail the tasks must cover (following this list literally must not break
  `--no-default-features`):
  - lib.rs re-export splits (L40–51): `http_client::{SsrfClientOptions,
    validate_uri}` → `#[cfg(feature = "remote")]`; `introspection::` split —
    `IntrospectionCacheOptions, IntrospectionResult, TokenIntrospector` ungated,
    `CachingTokenIntrospector` gated; `jwks::` split — `Jwk, JwksProvider`
    ungated, `RemoteJwksProvider` gated; `oauth2::` split — `TokenProvider`
    ungated, `ClientCredentialsProvider` gated. `introspection_auth` module and
    its re-export stay ungated (trait wrapper, reqwest-free).
  - oauth2.rs `#[cfg(test)] mod tests` (L238) uses `reqwest::Client::new()`
    throughout → gate under `#[cfg(all(test, feature = "remote"))]` (verify at
    edit time that every test in the module is remote-dependent; split out any
    offline test). Offline JWKS (`Jwk`/`JwksProvider`) and introspection tests
    stay ungated.
  - jwt.rs: the `RemoteJwksProvider`-backed harness spans lines 511–692 (line
    694 starts the offline `extracts_generic_groups_roles` test — do NOT gate
    it); that block gets `#[cfg(all(test, feature = "remote"))]`.
  - Doc links to gated types: `authn_cache.rs:87` and `permission_cache.rs:3`
    become plain text; the `tls_source.rs:1–2` module doc de-links
    `[`rustls::ServerConfig`]` (plain `rustls::ServerConfig` text) so no-tls
    rustdoc stays clean.
  - `TlsReloadHandler` and `TlsReloadRegistry` stay ungated (CONTEXT-MAP.md
    201–203 distinguishes the registry from the rustls-backed config source).
- camel-component-api: feature `tls`, optional rustls/rustls-pemfile, cfg markers
  (`tls_provider` module; `ServerTlsSource` + its tests; the `use rustls::…`
  import inside `tls_source.rs`; ALSO the `use std::path::PathBuf;` import —
  only `ServerTlsSource` uses it — gets `#[cfg(feature = "tls")]`). The retained
  `tls_source` module doc converts BOTH intra-doc links ([`ServerTlsSource`] and
  [`rustls::ServerConfig`]) to plain code text so no-tls rustdoc stays clean
  (isolated rustdoc check reproduces the broken link otherwise). The registry
  and its tests stay ungated (CONTEXT-MAP.md 201–203). The path-only self
  dev-dependency at Cargo.toml:52 (`camel-component-api = { path = ".",
  features = ["test-support", "traced-test-capture"] }`) gets
  `default-features = false` — otherwise it silently re-enables `tls` in the
  dev graph and a `--no-default-features --all-targets` check would no longer
  exercise TLS-off.
- Consumers per the audit table: manifest feature declarations only (plus the
  camel-cli normal-edge promotion).
- camel-cli: golden fixture two-line mechanical edit; no feature-table changes.

## Closure-proof method

- Lean-tree assertion is EXPLICITLY `-e features,no-dev` everywhere (proposal
  acceptance criteria included): camel-dsl's `[dev-dependencies]` include
  camel-component-http (which will enable `tls`), so dev graphs legitimately
  keep rustls while the no-dev tree of camel-processor/core/dsl/builder must
  show no `reqwest`/`rustls` edges.
- Published-default check: `cargo tree -p camel-auth` and `-p camel-component-api`
  selected alone keep reqwest/rustls.
- Per-crate compile proof: `cargo check -p <crate> --all-targets` for every
  consumer of either crate (unification hides omissions in `--workspace` runs).
  For camel-component-api the `--no-default-features --all-targets` variant MUST
  follow the self dev-dep fix above so it genuinely exercises TLS-off. The
  isolated camel-bundles check runs BOTH bare and with `--features security`
  (the security path activates the optional camel-auth remote edge).

## Architecture boundaries

Pure build hygiene: no Runtime/DSL/Components/Services behaviour change. The kernel
chain (camel-api -> camel-component-api -> camel-auth) keeps compiling without
rustls/reqwest; TLS-terminating components own their capability edge. ADR-0106 seam
semantics unchanged when `tls` is on (default). No pass-through features on
intermediate published crates (camel-core, camel-processor, camel-dsl,
camel-builder, camel-component-api): dependents of only those crates get the lean
closure — documented here per ADR-0090 (no external users; dependency-gating
features are not compatibility surfaces).

## Phases

Omitted — single-phase change.
