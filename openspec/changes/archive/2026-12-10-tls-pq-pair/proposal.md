# Proposal: tls-pq-pair

bd: rc-nzz4t (ADR-0106 migration step 2). Dependency-pair bump; no spec canon change.

## Why

Mission 698 (`tls-provider-seam`, commit `1f7bf14c9`) removed every ring TLS
provider call site and installed aws-lc-rs through one seam in
`camel-component-api`. The reason the rustls 0.23.48 + ureq 3.6.0 pair (Dependabot
PR #88) was held — clippy red on deprecated `ring::default_provider` — no longer
applies: the deprecation has no call site to fire on. Taking the pair moves the
workspace to rustls 0.23.48, which under the seam's default aws-lc-rs provider
prefers post-quantum key exchange (`X25519MLKEM768`) on both peers (an embedding
process that installed its own provider still overrides), and to ureq 3.6.0,
whose default backend moves from ring to aws-lc-rs. ureq 3.6.0 requires rustls
^0.23.48; ureq 3.5.2 already accepts 0.23.48, so the joint bump is mission
scope (ADR-0106 M2), not a lock necessity. `rustls` and `ureq` can then leave
the `dependabot.yml` ignore list — they were ignored only because this pair
could not land.

## What Changes

- `Cargo.lock`: rustls 0.23.47 → 0.23.48; ureq 3.5.2 → 3.6.0; `aws-lc-sys`
  0.45.0 and `aws-lc-rs` 1.18.1 do NOT move (rustls 0.23.48 still requires
  `aws-lc-rs ^1.18`; the dry-run lists exactly `rustls`, `ureq`,
  `ureq-proto`). The order's anticipated 0.45 → 0.47 move is not performed —
  minimal update, no unforced bump — and the park records that. No new
  `-sys` crate. Forced transitive of the pair,
  listed explicitly per spec-bless round 1: `ureq-proto` 0.7.1 → 0.7.2
  (ureq 3.6.0 requires `ureq-proto ^0.7.2`; no alternative resolution exists;
  it is ureq's own protocol crate). The mission order's transitive allowance
  names `aws-lc-*`/`rustls-*` only, so this single move is carried to the park
  as a deviation item for the master conductor to rule on before any merge.
- Manifests unchanged: workspace `rustls = { version = "0.23" }` and xtask
  `ureq = { version = "3" }` already resolve to the new pair; precision stays in
  the lock.
- xtask keeps its deliberate ureq feature set
  (`rustls-no-provider` + `rustls-webpki-roots` + `gzip`) and the
  `tls_provider::install_process_default()` seam install in `xtask::main` —
  decision recorded in design.md.
- Seam handshake test in `camel-component-api` extended to prove 0.23.48's
  preferred hybrid group on both peers (no new harness).
- `.github/dependabot.yml`: remove `rustls` + `ureq` ignore entries; one-line
  comment update.
- `crates/camel-cli/tests/fixtures/default-deptree.txt` regenerated via the
  documented pipeline if the closure oracle moves; changed lines inventoried.
- Stale xtask comments updated: the `main.rs` comment ("the ureq flip lands
  in task 1.8") and the matching `tls_seam_smoke.rs` header.
- xtask ureq HTTPS smoke: the existing `tls_seam_smoke.rs` re-run after the
  bump (production path) plus one new ignored explicit-provider test (no new
  dependency); both outputs go to the park.

Affected crates: `scripts/xtask` (provider-policy decision, two stale
comments, one new ignored test; no manifest change),
`camel-component-api` (test-only extension), `Cargo.lock`,
`crates/camel-cli` (fixture only). No runtime or component code changes.

## Acceptance criteria

- Zero new `#[allow(deprecated)]` / `#[expect(deprecated)]`: the marked
  suppression **sites** are compared before/after (exactly one site:
  `crates/components/camel-component-mcp/tests/server_resource_dispatch_test.rs:279`
  — a site move would also fail), and the ratchet
  `ratchet-allow-deprecated.max` stays exactly 1 (exact-count).
- Clippy registry command green with `-D warnings`.
- Ring evidence, exact strings: `cargo tree --workspace -e features`,
  `cargo tree --workspace --all-features -e features`, and
  `cargo tree -p camel-cli -e features` each succeed and contain zero
  occurrences of `rustls feature "ring"` (baselines all zero, 2026-12-10);
  `cargo tree -i rustls -e features` keeps zero ring edges; `cargo tree -i
  ring` dependents stay rcgen + x509-parser; both wasm targets keep camel-api
  TLS-free. The substring count (`grep -c ring`) is diagnostic only — it
  matches `string`/`roaring` etc. and is recorded before/after with delta 0.
- Seam handshake test proves the preferred hybrid group (hardcoded
  `X25519MLKEM768` plus exact `kx_groups[0]` equality) on both peers and the
  classical-only fallback still connects.
- xtask ureq HTTPS smoke, layered — both are network runs, executed
  explicitly after the bump and recorded in the park: (a) production path: the
  EXISTING `scripts/xtask/tests/tls_seam_smoke.rs` passes; (b) explicit-provider
  path: the new `scripts/xtask/tests/ureq_https_smoke.rs` sends a real HTTPS
  request through ureq 3.6.0 with the seam's provider passed via ureq's
  `TlsConfig` builder and records the HTTP 200 response. The local gate sweep
  is not TLS evidence (it makes no xtask network request), nor is
  `lint-publish-registration --online`.
- No new `-sys` crate in `Cargo.lock`; `aws-lc-sys` stays
  0.45.0 and `aws-lc-rs` stays 1.18.1 (no unforced bump).
- Closure oracle run; any fixture movement inventoried line-by-line.
- Full local gate sweep green, exit codes recorded in the park (including
  standalone `cargo audit` and `openspec validate`); park written, no merge
  from this session.

## Risk budget

Acceptable: the forced `ureq-proto` 0.7.1 → 0.7.2 move carried as a park
deviation item; lock-level transitive churn within `rustls-*`/`ureq-*`.
`aws-lc-sys` stays 0.45.0 — no C build change. Both xtask ureq feature names
exist in 3.6.0 (verified by the spec-bless expert), so no rename contingency.
Out of bounds: touching the provider seam's API, reintroducing ring anywhere,
any dependency bump outside rustls + ureq (+ their transitive aws-lc/rustls
moves), TLS behavior changes beyond what 0.23.48 itself changes.
