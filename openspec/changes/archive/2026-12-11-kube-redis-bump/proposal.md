# Proposal: kube-redis-bump

## Why

Dependabot PR #89 grouped `kube` 5.2 to 5.3 and `redis` 1.8.3 to 1.8.4
with the rustls/ureq pair. That pair landed separately (rc-nzz4t). The
two remaining bumps are held back only by the lockfile. bd rc-vobgj
asks this mission to land them as a reviewed lock move, not as a
Dependabot merge (CI cannot see ADRs, the ADR-0090 ratchet, or audit
exemptions).

## What Changes

- Move the lock to `kube` 5.3.x and `redis` 1.8.x with targeted
  `cargo update -p kube` and `cargo update -p redis`. No manifest
  edit, no feature change, no source change is planned.
- Record every moved package, separated into the two requested crates
  and their forced transitives. A transitive counts as forced only
  when the bumped family's manifest requirement is unsatisfiable by
  the locked version. Stop and report if any other package moves.
- Prove the workspace `kube` feature set (`client`, `rustls-tls`,
  `aws-lc-rs`, `runtime`, `derive`) still exists in 5.3 and that
  `aws-lc-rs` still wires to the rustls aws-lc-rs provider. If a
  feature was renamed or dropped, stop and report. Do not invent a
  replacement.
- Prove the TLS invariant (ADR-0106, `tls-provider-seam`): no
  `rustls feature "ring"` edge in any resolved rustls tree, and the
  remaining `ring` dependents stay confined to non-TLS roles.
- Run the camel-cli closure oracle (`feature_profiles`) before
  touching its golden fixture. The comparison ignores package
  versions by design (rc-2eal2), so a pass leaves the fixture
  untouched. A failure is a feature-closure drift: stop and report,
  do not regenerate over it.
- Run the consumer crate tests with the features that gate their
  code paths (`--all-features` where the crate declares
  `default = []`).

Explicitly excluded: any other crate bump, any manifest or feature
change, any TLS provider change, Dependabot or CI config edits, ADR
edits, merges, pushes, archives, and bd closure (master owns those).

## Acceptance criteria

- Lock diff contains only the two requested families and proven
  forced transitives, each recorded old to new.
- The five workspace `kube` features resolve unchanged; no feature
  is silently dropped; `aws-lc-rs` still selects the aws-lc-rs
  provider.
- Ring-edge count into rustls is 0 in the workspace, all-features,
  and camel-cli-scoped trees; `ring` dependents stay in named
  non-TLS roles.
- `feature_profiles` passes with the fixture untouched, or fails
  and the mission stops with the non-version diff reported.
- `camel-platform-kubernetes`, `camel-component-redis`, and
  `camel-redis-repo` tests pass, or Docker-only suites are named
  as CI-owned.
- Quality gates pass with exit codes recorded; the mission parks at
  the merge gate without merging.

## Risk budget

Acceptable: a forced transitive move proven forced by an
unsatisfiable manifest requirement, flagged in the park for master
sign-off when bd rc-vobgj did not name it. Not acceptable: an
unrelated crate move, a dropped or renamed feature, a ring edge, a
regenerated fixture that papers over closure drift, or a source
change made to accommodate the bump. Any of those stops the mission
for a human decision.
