# Design: tls-pq-pair

## Approach

Four mechanical moves, one test extension, all inside the ADR-0106 posture
mission 698 established (provider seam in `camel-component-api`, ring confined
to non-TLS roles).

1. **Lock bump (the pair).** `cargo update -p rustls --precise 0.23.48` and
   `cargo update -p ureq --precise 3.6.0` in the worktree root (one workspace
   lock; xtask is a member). Manifests stay at range pins
   (`rustls = { version = "0.23" }`, xtask `ureq = { version = "3" }`) — the
   workspace pins versions as ranges and keeps precision in the lock.
   Verified delta (round-3 dry run): `aws-lc-sys` 0.45.0 and `aws-lc-rs`
   1.18.1 do NOT move — rustls 0.23.48 still requires `aws-lc-rs ^1.18`; the
   dry run lists exactly `rustls`, `ureq`, `ureq-proto`. Do not force the
   order's anticipated aws-lc move; record its absence in the park.
   Forced by ureq 3.6.0 (spec-bless round 1): `ureq-proto` 0.7.1 → 0.7.2
   (`ureq 3.6.0` requires `ureq-proto ^0.7.2`; it is ureq's own protocol
   crate, so the move is part of taking ureq, not an unrelated bump). The
   order's transitive allowance names `aws-lc-*`/`rustls-*` only; the move is
   documented here and carried to the park as a deviation item for the master
   conductor's ruling before any merge.
   Evidence step: diff `Cargo.lock`, assert no new `-sys` crate. Ring
   evidence, exact strings: `cargo tree --workspace -e
   features`, `cargo tree --workspace --all-features -e features`, and
   `cargo tree -p camel-cli -e features` each succeed and contain zero
   occurrences of `rustls feature "ring"` (baselines all zero);
   `cargo tree -i rustls -e features` keeps 0 ring edges and `cargo tree -i
   ring` keeps rcgen + x509-parser as the only dependents; both wasm targets
   keep camel-api TLS-free.
   Note: the ordered gate expression `cargo tree --workspace -e features |
   grep -c ring = 0` is substring-polluted (`string`, `roaring`, `smartstring`,
   `substring` all match); baseline is 56 such lines. That count is diagnostic
   only (recorded before/after with delta 0); a flat substring count could mask
   one unrelated match disappearing while a ring edge appears, so the exact
   `rustls feature "ring"` metrics above are the assertions.

2. **xtask provider policy — KEEP.** ureq stays
   `default-features = false, features = ["rustls-no-provider",
   "rustls-webpki-roots", "gzip"]` and `xtask::main` keeps
   `camel_component_api::tls_provider::install_process_default()`.
   Reason, corrected per spec-bless round 1: ureq 3.x resolves TLS in the
   order explicit TLS config → installed process default → its feature-gated
   private aws-lc-rs fallback. Taking ureq 3.6.0's default features would NOT
   bypass the seam while the install stands (the process default wins). KEEP
   removes the fallback tier entirely: with `rustls-no-provider`, no private
   provider instance can ever be constructed, even if the `install_process_default()`
   line were ever dropped or missed — the failure mode is a loud error at
   request time instead of a silent second provider. That preserves exactly
   one provider instance per process (the seam contract,
   camel-component-api/CONTEXT.md) and keeps xtask's TLS posture explicit.
   `observation_agent` in `lint_publish_registration.rs` sets no TLS config,
   so it rides the process default unchanged. Both ureq feature names still
   exist in 3.6.0 (verified by the spec-bless expert), so no rename
   contingency is needed.
   Smoke instrument (round-2 fix; replaces the flawed "one-shot run of the
   online observation path", which demonstrably sends zero requests on a
   clean tree — `lint-publish-registration --online` exits `OK (0 findings)`
   having constructed no network client):
   - **Layer A — request-bearing evidence (committed test).** Add
     `scripts/xtask/tests/ureq_https_smoke.rs`, marked
     `#[ignore = "requires network: ureq HTTPS smoke (run explicitly)"]` so
     every default lane stays hermetic. The test process installs nothing
     (tls-provider-seam Install rule) and reproduces the
     `observation_agent` builder chain (`lint_publish_registration.rs:378-383`;
     the function is private, so the chain is reproduced, not called) with the
     seam's provider passed explicitly through ureq's own TLS config builder:

     ```rust
     ureq::Agent::config_builder()
         .timeout_global(Some(timeout))
         .tls_config(
             ureq::tls::TlsConfig::builder()
                 .provider(ureq::tls::TlsProvider::Rustls)
                 .unversioned_rustls_crypto_provider(
                     camel_component_api::tls_provider::crypto_provider(),
                 )
                 .build(),
         )
         .build()
         .new_agent()
     ```

     ureq 3.x accepts no prebuilt `rustls::ClientConfig`
     (`ConfigBuilder::tls_config(v: TlsConfig)`, ureq 3.6.0
     `src/config.rs:548`) and re-exports neither `rustls` nor `webpki-roots`;
     `RootCerts::WebPki` is the `TlsConfig` default, served by the
     already-enabled `rustls-webpki-roots` feature. So xtask needs NO new
     dev-dependency and its `Cargo.toml` stays byte-identical. This is the
     spec-blessed pattern for tests — "tests … build configs through the
     seam" (`tls-provider-seam` Install rule; ADR-0106 §3). The test GETs
     `https://crates.io/api/v1/crates/serde`, asserts HTTP 200 and records
     the status. The mission runs it explicitly (`cargo test -p xtask --test
     ureq_https_smoke -- --ignored`) and records the output in the park.
   - **Layer B — production path (existing, request-bearing, network).**
     Ureq 3.6.0's process-default pickup inside xtask's own binary is proven
     by the EXISTING ignored test `scripts/xtask/tests/tls_seam_smoke.rs`
     (ADR-0106 §3 instrument, added by mission 698): it runs the real
     `xtask` binary — whose `main` installs through the seam — as
     `lint-bridge-versions --check-releases`, which sends real HTTPS requests
     with NO TLS config, and fails on a provider panic or a transport error.
     The mission re-runs it after the bump (`cargo test -p xtask --test
     tls_seam_smoke -- --ignored`) and records the output in the park, and
     updates its stale header ("Task 1.8 runs it once …"). It is the only
     request-bearing evidence for the production path: the local gate sweep
     makes no xtask network request (`lint-bridge-releases` is in the default
     skip list, `scripts/gates-local.sh:53-54`) and `lint-publish-registration
     --online` sends zero requests on a clean tree, so the sweep proves only
     that `main()` installs without panicking. The seam child tests and the
     unchanged install line stay as supporting evidence; the bumped handshake
     semantics are proven by the extended seam tests (approach 3).
   The stale `main.rs` comment ("the ureq flip lands in task 1.8") is updated
   to state the landed pair.

3. **Handshake proof, existing harness.** Extend
   `crates/components/camel-component-api/src/tls_provider.rs`'s
   `pq_handshake_negotiates_x25519mlkem768`: in addition to the existing
   `X25519MLKEM768` assertions on both peers, assert the negotiated group equals
   the FIRST entry of the seam provider's `kx_groups` preference list on both
   peers — that proves "the hybrid group this rustls version prefers" without
   hardcoding a second name that a later bump would move. The
   `classical_only_server_negotiates_x25519` test already proves the fallback;
   it is kept unchanged (still must pass under 0.23.48). No new harness, no new
   child-process mode, no seam API change. Scope of the "always prefers PQ"
   claim: the seam's default aws-lc-rs provider; an embedding process that
   installed its own provider keeps overriding group preferences by design.

4. **Dependabot ignore removal.** In `.github/dependabot.yml` (the one allowed
   `.github/*` edit): delete `- dependency-name: "ureq"` and
   `- dependency-name: "rustls"`, replace the pair-hold comment with one line
   stating the pair landed as ADR-0106 mission 2 (bd rc-nzz4t) and flows with
   the monthly groups again. `syn` and `wasmtime*` entries stay.

5. **Closure oracle.** Run the documented pipeline (header of
   `crates/camel-cli/tests/fixtures/default-deptree.txt` /
   `feature_profiles.rs`): `CARGO_TERM_COLOR=never cargo tree -p camel-cli -e
   features,no-dev --prefix none --locked` + normalization + `LC_ALL=C sort -u`.
   If the fixture moves, inventory the changed lines (the version-agnostic
   comparator makes pure version bumps a no-op; feature-edge changes are the
   real signal — e.g. a ureq feature-line change would NOT appear here since
   ureq is xtask-only, but a rustls feature change could). Run
   `cargo test -p camel-cli --test feature_profiles`.

## Spec impact

`skip_specs: true`. Evidence gathered 2026-12-10 in this worktree and
independently re-verified by the spec-bless expert (round 1):

- `grep -rEn '0\.23\.4[0-9]|3\.5\.2|3\.6\.0|0\.45\.0|0\.47' openspec/specs/`
  → no hits: no spec pins any of the moved versions (the expert's
  version-bounded search agrees, including `ureq-proto`).
- Specs mentioning rustls (`tls-provider-seam`, `camel-http`,
  `http-test-harness`, `mail-component`) reference it as feature names inside
  dependency-manifest excerpts or as the seam's provider semantics; those
  excerpts quote range-level pins only, all satisfied by the new pair.
- The `tls-provider-seam` requirements (ring-free resolved feature tree
  including dependency default features; provider construction only inside the
  seam; binaries install once through the seam) remain true under the pair and
  are re-proven by the exact-string inverse-tree evidence and the clippy
  registry run; its hybrid-handshake contract
  (`tls-provider-seam/spec.md:122–147`) is what the extended test proves.
- ureq appears in a spec only as an example of a dependency whose default
  features must not select a ring TLS provider edge — 3.6.0 keeps that true.

If implementation reveals a spec sentence that actually states
provider/version behavior normatively, work stops and the delta is reported
before proceeding (mission deliverable 5).

## Affected crates

- `scripts/xtask`: no manifest change at all (byte-identical `Cargo.toml`);
  stale comments updated (`main.rs`, `tls_seam_smoke.rs` header); one new
  committed `#[ignore = "requires network: …"]` integration test
  (`scripts/xtask/tests/ureq_https_smoke.rs`); the existing `tls_seam_smoke.rs`
  re-run as production-path evidence.
- `camel-component-api`: test-only extension in `tls_provider.rs` `#[cfg(test)]`.
- `Cargo.lock`: exactly `rustls`, `ureq`, `ureq-proto` — no aws-lc move, no new
  package, no xtask dev-dep edge.
- `crates/camel-cli`: fixture only (conditional).
- `.github/dependabot.yml`: ignore-list removal.

## Architecture boundaries

No Runtime / DSL / Components / Services / Languages / Functions surface
changes. The seam module's public API is untouched (spec forbids; reviewer
refuses). All Rust edits are tooling comments, one `#[cfg(test)]` module
extension, and one ignored integration test under `scripts/xtask/tests/`.
Data/control-plane split unaffected.

## Alternatives considered

- **Take ureq's default backend (aws-lc-rs).** Rejected: while the process
  default would still win while the seam install stands, it re-arms ureq's
  private aws-lc-rs fallback tier — a second provider instance becomes
  constructible the moment the install line is dropped, silently. Providerless
  makes the fallback impossible and keeps the failure loud.
- **Bump rustls without ureq.** Rejected: the mission order takes the pair as
  one unit and ureq 3.6.0's default-backend flip is the ADR-0106-aligned end
  state. (Not a lock necessity: ureq 3.5.2 already accepts rustls 0.23.48.)
- **Tighten the workspace pin to `rustls = "0.23.48"`.** Rejected: workspace
  pins are range-level by convention; lock carries precision; churns the
  manifest excerpt a spec quotes for zero protective value.
