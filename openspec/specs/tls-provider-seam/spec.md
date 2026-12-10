# tls-provider-seam Specification

## Purpose
TBD - created by archiving change tls-provider-seam. Update Purpose after archive.
## Requirements
### Requirement: Process provider resolution

The shared TLS provider seam in `camel-component-api` SHALL expose a
resolver that returns the process crypto provider as an
`Arc<rustls::crypto::CryptoProvider>`: the installed process default when
one exists; otherwise the rustls aws-lc-rs default provider, built WITHOUT
installing it (resolution SHALL NOT mutate process state). Resolution
SHALL never override a provider installed by an embedding process.
Libraries SHALL build every rustls `ClientConfig` and `ServerConfig`
through `builder_with_provider` with the seam's provider, except where a
dependency owns its TLS builder (SMTP: `lettre::TlsParameters`, which
honors an installed process default and otherwise falls back to its own
aws-lc-rs feature).

#### Scenario: process default installed

- **GIVEN** a binary entry point installed a provider through the seam
- **WHEN** a library resolves the provider through the seam
- **THEN** the installed process default is returned unchanged

#### Scenario: no process default installed

- **GIVEN** a process where no crypto provider has been installed
- **WHEN** a library resolves the provider through the seam
- **THEN** the returned provider is the rustls aws-lc-rs default provider
  and no process default becomes installed as a side effect

### Requirement: Install rule

Only binary entry points (`main` functions and their direct test-support
binaries and benchmark contenders) SHALL install a crypto provider, and
only through the seam's install function. The install SHALL succeed only
when the seam wins the process's first installation: if an embedding
process already installed a provider, the seam's first call SHALL return
an error carrying that installed provider. Once the seam has won, every
subsequent attempt SHALL return an error carrying the installed provider.
No attempt SHALL replace the installed winner, and no attempt SHALL
panic. Library crates and tests SHALL NOT install a provider and SHALL
NOT call `CryptoProvider::install_default`; tests rely on the single
enabled rustls provider feature or build configs through the seam. The
seam's own semantics tests MAY install in an isolated child process, and
only there: the child is the instrument that verifies first-install-wins
and the no-replacement property, it installs nothing in the test process,
and it exists only to prove this requirement.

#### Scenario: binary installs once

- **GIVEN** a binary entry point such as `camel-cli`
- **WHEN** its `main` installs through the seam before any TLS client
  starts, and a second install attempt follows in the same process
- **THEN** the first install wins, the first attempt returns success, and
  the second attempt returns an error carrying the installed provider
  without replacing it

#### Scenario: embedding process installed first

- **GIVEN** an isolated child process that installed a distinguishable
  provider before touching the seam
- **WHEN** the seam resolver and the seam installer are called
- **THEN** the resolver result, the installer's error payload, and the
  process default obtained from rustls are all the same instance as the
  preinstalled provider (`Arc::ptr_eq`), and the preinstalled provider is
  never replaced

#### Scenario: isolated-process evidence

- **WHEN** the seam's semantics are tested
- **THEN** each branch (install-once, resolver-after-install,
  resolver-before-install, preinstalled-winner) is proven in its own child
  process spawned by the test, and the test runner process itself never
  installs a provider

#### Scenario: no scattered installs

- **WHEN** the workspace source tree is searched for
  `CryptoProvider::install_default` and both provider-constructor
  namespaces (`rustls::crypto::ring`, `rustls::crypto::aws_lc_rs`)
- **THEN** the only code references live inside the seam module

### Requirement: Ring TLS provider confinement

No crate that carries a rustls TLS endpoint SHALL enable a ring TLS
provider feature (`rustls/ring`, `tokio-rustls/ring`, `lettre/ring`,
`lapin/rustls--ring`, `tonic/tls-ring`), proven at the resolved feature
tree level — including edges selected by dependency default features
(kube, testcontainers, testcontainers-modules, sqlx, ureq) — and no source
outside the seam SHALL name a provider constructor or installer; a
`clippy.toml` `disallowed-methods` rule SHALL enforce the source rule. ring
stays allowed only in non-TLS roles (rcgen, x509-parser, hickory, quinn,
surrealdb-core under wasm). `camel-api` SHALL carry no TLS provider crate
on either wasm target.

#### Scenario: resolved feature tree is ring-free

- **WHEN** `cargo tree --workspace -e features -i rustls`,
  `cargo tree --workspace --all-features -e features -i rustls`, and the
  `camel-cli`-scoped equivalent are produced after the flip
- **THEN** no `ring` feature edge into rustls exists in any of them, and
  every remaining `ring` edge in `cargo tree -i ring` belongs to a named
  non-TLS role

#### Scenario: disallowed-methods rule

- **WHEN** the clippy registry command runs on the workspace
- **THEN** no source outside the seam module references a disallowed
  provider constructor or installer, and the seam module file carries the
  only `#[expect(clippy::disallowed_methods)]`

#### Scenario: wasm kernel stays TLS-free

- **WHEN** the `camel-api` dependency trees are produced for
  `--target wasm32-wasip2` and `--target wasm32-unknown-unknown`
- **THEN** neither tree contains rustls, ring or aws-lc crates, and the
  established wasip2 no-JS count (web-time, gloo, js-sys, wasm-bindgen)
  remains zero

### Requirement: Post-quantum key exchange by default

Under the workspace default (no process provider installed), rustls TLS 1.3
endpoints built through the seam SHALL offer the hybrid post-quantum group
`X25519MLKEM768` and negotiate it when the peer supports it; with a
classical-only peer they SHALL still complete over `X25519`. An embedding
process that installed its own provider first keeps that provider's
behavior. No protocol-version, certificate-verification, or root-store
setting changes with the provider.

#### Scenario: hybrid post-quantum handshake

- **GIVEN** a rustls client and server both building their configs with
  `builder_with_provider(seam)` over an in-memory record pipe, with no
  process default installed
- **WHEN** the handshake completes
- **THEN** both peers report `X25519MLKEM768` as the negotiated key
  exchange group

#### Scenario: classical-only peer fallback

- **GIVEN** a server whose provider restricts key exchange groups to
  `X25519` and a client resolved through the seam
- **WHEN** the handshake completes
- **THEN** the handshake completes and BOTH peers report `X25519` as the
  negotiated key exchange group

