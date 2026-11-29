# Proposal: gate-registry-cover

## Why

Two crates fall outside the local gate registry, so a whole class of failure
is invisible to a local sweep:

- `camel-component-redis` is absent from the `doc-build` gate in
  `AGENTS.md ## QUALITY GATES`. Mission 647 (rc-ys8we) proved that rustdoc
  private-intra-doc-link rot in this crate is silent because no gate builds
  its docs; 18+ links had rotted before that mission. There is a matching
  hand-copied step in `.github/workflows/docs.yml` that
  `cargo xtask lint-gate-parity` keeps in lock-step.
- `camel-component-seda` has no row in `AGENTS.md ## COMPONENT LANES`. The
  mission-655 sweep printed `NO LANE for camel-component-seda` (non-blocking
  only because rc-t1klk's "integration surface" premise is stale — the crate
  has no `tests/**`), so its tests never run in a local sweep when the crate
  is touched.

Registry wiring only. No product code, no behaviour change.

## What Changes

- `AGENTS.md` `doc-build` gate: add `-p camel-component-redis` to the same
  one-line command.
- `.github/workflows/docs.yml` `Build Rustdoc` step: add
  `-p camel-component-redis \` in the same commit (lint-gate-parity).
- `AGENTS.md ## COMPONENT LANES`: add one `local` row for
  `camel-component-seda` running `cargo test -p camel-component-seda`.
- Deliberately excluded: an `--all-features` doc-build leg for redis (the
  registry gate is default-features across all listed crates; widening it is
  a separate decision and would hold product-doc failures outside this
  mission's scope). A follow-up bd records the residual gap.
- Deliberately excluded: any other crate not already in either list.

## Acceptance criteria

- `cargo xtask lint-gate-parity` exits 0 with the registry and docs.yml both
  carrying `camel-component-redis`.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps`
  exits 0 on today's tree.
- `cargo test -p camel-component-seda` exits 0 from the lane row.
- `bash scripts/gates-lanes-test.sh` exits 0 (its fixtures are synthetic, no
  fixed row count against the real table — verified by reading the suite).
- `bash scripts/gates-local.sh` exits 0 as a transient systemd unit.
- doc-build timing before/after recorded in the park.

## Risk budget

Low. Edits are one line in three places; the only failure modes are a parity
mismatch (caught by lint-gate-parity) and a bigger local sweep (measured).
No product code is touched, so no runtime risk.
