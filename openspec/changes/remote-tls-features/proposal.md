# Proposal: remote-tls-features

## Why

`camel-processor -> camel-component-api -> camel-auth` drags `reqwest`, `rustls` and
`tokio/net` into every build that only needs the kernel (processors, routes, DSL).
Baseline evidence (worktree base `65afca4e9`): `cargo tree -e features,no-dev` shows
14 reqwest feature edges and 78 rustls feature edges in EACH of camel-processor,
camel-core, camel-dsl, camel-builder. Hosts and library users that need only the
kernel pay for the HTTP/TLS clients and their SSRF-guarded client.

bd: **rc-kbu4x.3** (child of epic rc-kbu4x; owner decision OD-1 2026-12-06 lives in
the ticket: preserve the published default behaviour).

## What Changes

- `camel-auth` gains feature `remote = ["dep:reqwest", "tokio/net"]`, `default =
  ["remote"]`; the reqwest-typed items (`http_client` module, `RemoteJwksProvider`,
  `ClientCredentialsProvider`, `CachingTokenIntrospector`) get `#[cfg(feature =
  "remote")]`. The reqwest-free traits and types (`Jwk`, `JwksProvider`,
  `TokenProvider`, `TokenIntrospector`, `IntrospectionAuthenticator`) stay ungated so
  kernel consumers compile unchanged.
- `camel-component-api` gains feature `tls = ["dep:rustls", "dep:rustls-pemfile"]`,
  `default = ["tls"]`; `tls_provider` (whole module) and `ServerTlsSource` get gated.
  `TlsReloadHandler`/`TlsReloadRegistry` stay ungated (rustls-free plumbing that
  camel-core uses).
- Workspace entries for both crates get `default-features = false`; internal
  consumers that need the capability declare `features = ["remote"]` / `["tls"]`
  explicitly. Published crate defaults stay ON (external users see no change).
- The cli-feature-profiles golden fixture receives a mechanical two-line edit —
  `camel-auth feature "default"` -> `feature "remote"`, `camel-component-api feature
  "default"` -> `feature "tls"` — NOT a regeneration (the test's bilateral version
  canonicalization, rc-2eal2, already tolerates the stale version rows). Fresh,
  version-sensitive normalized `cargo tree -e features,no-dev --locked` captures
  before and after prove the closure moved by exactly that swap for the default
  profile and all three flavors. Delta spec pins the new golden contract.
- NOT included: the camel-auth wasm32 crypto backend (A4), any auth/TLS behaviour
  change, any dependency addition/removal/version change.

## Acceptance criteria

- `cargo tree -p camel-{processor,core,dsl,builder} -e features,no-dev` shows no
  `reqwest` and no `rustls` edges (baseline had 14/78 per crate).
- `cargo tree -p camel-auth` / `-p camel-component-api` selected alone still show
  reqwest/rustls (published defaults preserved).
- camel-cli closure: identical to baseline for slim, regular+exec and flavor-full,
  modulo the documented feature-line swap (proven by version-sensitive fresh-tree
  comparison); golden test passes on the mechanically edited fixture (no
  regeneration).
- Per-crate builds pass: both gated crates with `--no-default-features` and with the
  feature alone; every consumer crate with `--all-targets`.

## Risk budget

- Feature-unification omissions hidden by `--workspace` builds are the known p2
  failure class — mitigated by per-crate `cargo check -p <crate> --all-targets` for
  every consumer.
- Kernel dependents of only intermediate crates lose the remote providers
  transitively — intended, documented in design.md (ADR-0090 posture).
