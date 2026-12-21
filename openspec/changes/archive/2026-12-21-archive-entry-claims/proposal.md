# Proposal: archive-entry-claims

## Why

Archive splitters (`zip_splitter.rs` `zip_entry_to_exchange`, `tar_splitter.rs`
`tar_entry_to_exchange`) build per-entry fragment exchanges from parsed archive
data. They copy the parent's headers, properties, pattern, and OTel context —
but never split the parent's `InFlightClaim` onto the entry. The entries are
fanout branches of a claimed parent (rc-ulmo6's drainclaim semantics), yet they
stay uncounted on the context-global drain gauge, so the rc-ulmo6 false-zero
settle class remains reachable via archive-split routes: when the parent
exchange completes, the gauge can hit zero while entry exchanges are still in
flight, and a test driver settles early.

The blessed rc-ulmo6 delta spec explicitly carved tar/archive per-entry
construction out of the fanout-claim scope (holistic r_glm flagged the residual
risk; bd rc-ntzhb). Canon already says the split-fragment construction seam is
IN scope for "any equivalent segment/streaming fragment builder"; the archive
entry builders are exactly such equivalent builders — the carve-out sentence is
stale relative to the parent relation they actually carry.

## What Changes

- `crates/camel-processor/src/zip_splitter.rs`: `zip_entry_to_exchange` splits
  the parent's carried claim onto each entry exchange (one line, the exact
  `fragment_exchange`/`branch_clone` expression).
- `crates/camel-processor/src/tar_splitter.rs`: same for `tar_entry_to_exchange`.
- `openspec/specs/observability` delta: MODIFIED requirement
  "Branch-exchange construction splits the in-flight claim" — archive per-entry
  exchanges built from a claimed parent are brought IN scope; the carve-out is
  narrowed to fresh-construction sites that genuinely carry no relation to a
  claimed parent; existing scenarios keep, zip/tar entry scenarios added.
- Claim tests inline in both splitter files using the real
  `InFlightGauge`/`InFlightClaim` harness (gauge totals, independent release,
  unclaimed parent).

Explicitly excluded: `camel-api` changes (the fix uses the existing public
`InFlightClaim::split()` semantics); `docs/**`; ADRs; route-compiler or
pipeline changes; `camel-core`.

## Acceptance criteria

- A zip or tar entry exchange built from a claimed parent carries its own
  sibling claim; the parent claim stays live and unchanged; gauge total is
  parent + N entries while all are alive.
- Each entry's claim releases independently (entry claim outlives the parent
  exchange when held).
- An unclaimed parent produces entries with no claim (no panic).
- Existing zip/tar splitter tests stay green (counts recorded before/after).
- `openspec validate archive-entry-claims --type change --json` passes.

## Risk budget

Minimal: two one-line additions plus tests in already-covered files. Acceptable
risk: none new — the split expression is byte-identical to the proven
`branch_clone`/`fragment_exchange` seam. Out of bounds: making `InFlightClaim`
`Clone`, touching `Exchange::clone` semantics, or changing `camel-api`.

## Affected crates

`camel-processor` (+ openspec change dir). bd: rc-ntzhb.
