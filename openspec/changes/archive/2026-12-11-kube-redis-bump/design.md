# Design: kube-redis-bump

## Approach

The workspace pins already permit the targets: `kube = "5"` (Cargo.toml
line 190, `default-features = false`, features `client`, `rustls-tls`,
`aws-lc-rs`, `runtime`, `derive`) and `redis = "1"` (line 212). Only
`Cargo.lock` moves, via `cargo update -p kube` and `cargo update
-p redis`; then features, TLS invariant, closure oracle, and
consumer tests are proved. No manifest or source edit is
planned. If the lock move alone does not build and test green, stop
and report instead of patching source: a code fix is a different
change with its own blessing.

### Probe results (design time, base 004df955b, all verified)

- `cargo update -p kube --dry-run` exits 0, locks 6 packages: `kube`,
  `kube-client`, `kube-core`, `kube-derive`, `kube-runtime` 5.2.0 to
  5.3.0, plus `ahash` 0.8.12 to 0.8.17. `cargo update -p redis
  --dry-run` exits 0, locks only `redis` 1.8.3 to 1.8.4.
- `ahash` forcing (registry index metadata): `kube-runtime` 5.2.0
  requires `ahash ^0.8.7`; 5.3.0 requires `^0.8.14`. Locked 0.8.12
  cannot satisfy `^0.8.14`, so the move is forced. At base `ahash`
  0.8.12 has 8 direct dependents (`kube-runtime` plus `jsonschema`,
  `jsonschema-value`, `quick_cache`, `referencing`, `rhai`,
  `surrealdb-catalog`, `surrealdb-idx`); 0.8.x unification moves all
  8, and the 7 shared dependents are expected passengers, not a stop
  trigger. `cargo tree -i ahash` shows dependents, not forcing.
- Stop rule: stop if no bumped-family requirement is incompatible
  with a moved transitive's locked version, or if any package other
  than `kube*`, `redis`, and proven-forced transitives moves. bd
  rc-vobgj names only `(kube-client, kube-runtime, kube-core, redis
  internals)`; `kube-derive` (forced by kube's `derive` feature) and
  `ahash` are documented deviations the park flags for master
  sign-off before merge.
- Features (registry metadata): `kube` 5.2.0 and 5.3.0 expose
  identical feature keys; 5.3.0 keeps `aws-lc-rs =
  ["kube-client?/aws-lc-rs"]` and `kube-client` 5.3.0 keeps
  `aws-lc-rs = ["hyper-rustls?/aws-lc-rs"]`. The selected provider
  is unchanged. Implementation re-proves this on the resolved tree.
  A renamed or dropped feature stops the mission; ADR-0106 forbids
  inventing a replacement.

### Spec check (deliverable 6)

No spec in `openspec/specs/**` pins `kube` 5.2, `redis` 1.8.3, or
`ahash` 0.8.12 (searched). The binding invariants are behavioral and
stay true: `tls-provider-seam` (ring-free resolved tree, kube edges
included) and `cli-feature-profiles` (camel-cli default feature
closure unchanged; its test canonicalizes versions, so a
version-only move cannot change the asserted closure). Hence
`skip_specs: true`, no delta spec.

### Closure oracle and fixture

Run `cargo test -p camel-cli --test feature_profiles` first, without
editing `crates/camel-cli/tests/fixtures/default-deptree.txt`. The
golden comparison ignores versions by design (rc-2eal2). Expected:
pass, fixture untouched. Verified at base: live tree output already
differs from the fixture on two unrelated version lines
(`email-encoding` 0.4.3 to 0.4.4, `lettre` 0.11.25 to 0.11.26), so
regeneration would inject unrelated churn and is forbidden. If the
oracle fails, the diff is non-version drift (crate or feature-edge
added/removed): stop and report the `missing`/`extra` lines. Never
regenerate over a failure.

### TLS invariant (tls-provider-seam)

Capture each `cargo tree` exit code independently of the count
(`grep -c` exits 1 on zero). Before and after: 0 occurrences of
`rustls feature "ring"` in `cargo tree --workspace -e features -i
rustls`, in the `--all-features` variant, and in `cargo tree -p
camel-cli -e features -i rustls`. `cargo tree --workspace
--all-features -i ring` direct dependents stay confined to named
non-TLS roles (base: `rcgen`, `x509-parser`); a new dependent stops
the mission.

### Consumer tests and feature proofs

`camel-component-redis` and `camel-redis-repo` declare
`default = []`; TLS, sentinel, and cluster code and tests sit
behind `#[cfg(feature = ...)]`, so bare `cargo test -p` skips them.
Run both with `--all-features`. Run `cargo test -p
camel-platform-kubernetes` (its `wiring_test.rs` returns early
without a kubeconfig; `src/` unit tests use the fake API). Prove
features on resolved trees: `cargo tree -p
camel-platform-kubernetes -e features -i kube` shows all five
workspace features; `cargo tree -p camel-component-redis
--all-features -e features -i redis` shows `tokio-comp`, `aio`,
`script`, `sentinel`, `tls-rustls-webpki-roots`,
`tokio-rustls-comp`. Docker suites stay named CI-owned, never
silently skipped: `kubernetes_test`, `redis_test`,
`redis_repositories_test`, `camel-integration-test --features
redis`, camel-cli `itest-e2e`.

## Affected crates

- `camel-platform-kubernetes`: consumes `kube`; tests prove the 5.3
  surface.
- `camel-component-redis`: consumes `redis`; `--all-features` tests
  prove 1.8.4 including TLS and sentinel paths.
- `camel-redis-repo`: consumes `redis` via the repository path;
  `--all-features` tests prove that path.
- `camel-cli`: no code change; `feature_profiles` is the oracle,
  fixture untouched.

## Architecture boundaries

No code changes in any plane; the data/control split is untouched.
The only contract in play is ADR-0106: provider stays `aws-lc-rs`,
ring stays confined to non-TLS roles, proven at feature-tree level.

## Alternatives considered

- Landing Dependabot PR #89 as-is: rejected by bd rc-vobgj; PRs are
  not a merge path here.
- Manifest edit to bump: rejected. The pins admit the targets;
  editing manifests widens blast radius and invites feature drift.
- Bare `cargo update`: rejected. It moves unrelated crates and
  breaks the recorded-inventory criterion.
- Regenerating the golden fixture: rejected. The comparison
  ignores versions (rc-2eal2), live output already carries two
  unrelated version lines, and regeneration could hide real drift
  behind a green test.
