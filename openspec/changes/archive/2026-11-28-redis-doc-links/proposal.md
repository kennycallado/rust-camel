# Proposal: redis-doc-links

## Why

`rc-ys8we` reports that `RUSTDOCFLAGS="-D warnings" cargo doc -p
camel-component-redis --no-deps` exits 101 on main at `2942dfe79` with 12
`rustdoc::private_intra_doc_links` errors in public doc comments. The
AGENTS.md `doc-build` gate does not cover this crate, so the class stayed
invisible to CI and to every local sweep.

This branch is cut from main at `be3e6a26c`. On that tree the acceptance
command exits **0** from a cold target: the twelve sites named by the ticket
were downgraded to plain code spans in `82669850d` (2026-11-21, the redis SCAN
mission) after the ticket was filed. The fix never referenced `rc-ys8we`, so
the ticket stayed open and the fleet re-dispatched it as mission 647.

A default-feature build does not document feature-gated items. Sweeping with
`--all-features` surfaces **one more link of the same class**, still broken on
main:

- `topology.rs:394`, doc of `SentinelTopology::new_with_ca` (public under
  `sentinel` + `tls`), links `[`StandaloneTopology::new_with_ca`]`, which is
  `pub(crate)`. The all-features doc build exits 101 on `be3e6a26c`.

So the change has two parts: repair that one link, and record the evidence
plus a gate-coverage recommendation.

## What Changes

- **One doc-comment edit** in
  `crates/components/camel-redis/src/topology.rs:394`: replace the private
  intra-doc link with a plain code span.
- No visibility change, no `#[doc(hidden)]`, no `#[allow(rustdoc::...)]`, no
  new dependency, no behaviour change.
- `design.md` records the full fixed-link table (`file:line` → before → after,
  target visibility) and the evidence commands.
- `tasks.md` records the executable verification steps, including the red-first
  all-features run and the negative controls that prove the lint is armed.
- Gate coverage: a follow-up bd (created by task 1.5) proposes the one-line
  AGENTS.md change. It is explicitly **not** part of this diff because the gate
  list is shared with CI.
- Spec: `skip_specs: true`. No requirement or behaviour is added or removed.

## Acceptance criteria

- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps`
  exits 0 after `cargo clean -p camel-component-redis`, and again on an
  immediate second run.
- `RUSTDOCFLAGS="-D warnings" cargo doc -p camel-component-redis --no-deps
  --all-features` exits 101 before the topology fix and 0 after it.
- A temporary re-link of one private target makes the default-feature command
  exit 101 with `private_intra_doc_links`, and reverting restores a clean tree.
- `cargo test -p camel-component-redis --no-run` exits 0.
- `git diff be3e6a26c -- crates/ scripts/` contains exactly one changed line:
  `topology.rs:394`, a `///` line.
- `openspec validate redis-doc-links --type change --json` passes.
- The park records the gate-coverage recommendation and the new bd id.

## Risk budget

Doc-only. The single source edit changes a doc comment; zero behaviour change
is possible. The acceptable risk is that a future regression reopens the class;
the gate-coverage follow-up is the durable mitigation.
