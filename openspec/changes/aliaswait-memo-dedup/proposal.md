# Proposal: aliaswait-memo-dedup

## Why

The landed aliaswait change (`d1f61ba1`, archived 2026-09-22) deferred three
e_glm findings on the `lint-unbounded-wait` resolver (bd `rc-jto7c`):

1. **The expand memo is a no-op.** `expand_inner` inserts into its `memo`
   only when `visited.is_empty()` — true only for the root call — and every
   recursive branch passes a non-empty `visited`, so no lookup is ever
   served. The archived tasks.md-5 mandate ("Deduplicate and memoize within
   a single expansion call … so the branch product stays finite and cheap")
   is not delivered: a named-multimap fan-out re-expands the same
   `(path, visited)` suffix repeatedly (worst case exponential in distinct
   leading names).
2. **`candidates()` never dedups.** Readings union across scopes; identical
   `(path, provenance-kind)` readings from shadow-duplicate imports (same
   name re-imported in nested chain scopes or duplicate same-scope bindings)
   survive as separate `Named` candidates, so rule 1's "no other Named
   candidate" check refuses to bind and a genuinely bounded wait is
   over-reported as unbounded.
3. **`BodyNestedCollector` misses uses in mods.** A `mod` inside a test fn
   body descends (depth accounting, nested fns) but its `Item::Use` items
   are never collected — asymmetric with `visit_block`, which collects uses
   from every nested block.

Correctness of lint verdicts is unaffected by (1); (2) and (3) are
dev-tool precision defects. Blast radius is the xtask dev-tool only.

## What Changes

- `expand_inner`: key the memo by the expansion inputs' visited set
  (`(path, visited)`), serve lookups from it, and drop the
  `visited.is_empty()` insert guard — delivering the visited-state
  memoization the archived design names. Resolver precedence rules,
  cycle truncation, and per-call (never cross-fn) memo scope unchanged.
- `candidates()`: dedup the final candidate list at every exit by
  `(path, provenance kind, from_body_top_or_chain)` with the greatest
  (innermost) depth retained for depth-bearing kinds. Conflicting
  (different-path) readings still block; rule text and its existing
  guards unchanged.
- `BodyNestedCollector` mod-interior gap: **documented limitation
  (parked)** — recording mod-in-fn uses would leak mod-local aliases
  into enclosing expansion and can suppress real unbounded waits
  (false negatives); the only legitimate consumers (code inside the
  mod) are out of scan scope. Pinned by an adversarial no-leak
  regression test; deferral recorded on bd and in the module doc.
- Tests: instrumented invocation-local call-count memo test
  (deterministic, per-thread, no wall-clock; includes a reconvergence
  discriminator for visited-state keying), shadow-duplicate dedup
  regression test, adversarial no-leak regression test; existing
  `cargo test -p xtask` aliaswait suite stays green.
- Ratchet ceiling unchanged (0). Spec: ADD a requirement to canon
  `test-determinism` (canon currently requires only cycle termination
  and precedence rules — the memo/dedup mandate lived in the archived
  tasks.md, not in canon).

Affected crates: `xtask` (dev-tool). bd: `rc-jto7c`.

## Acceptance criteria

- Memo serves lookups: instrumented `expand_inner` call count on a
  depth-L identical-edge chain is linear-ish (bounded constant × L),
  where the pre-fix count is ~2^L; same path under different visited
  sets yields distinct (correct) readings.
- Shadow-duplicate identical readings dedup to one candidate (greatest
  depth kept); rule 1 binds; the regression test fails before the fix
  and passes after.
- Mod-local aliases do not leak into enclosing resolution (no-leak
  regression test); the collector limitation is documented on bd and
  in the module doc.
- `cargo test -p xtask` green; `cargo xtask lint-unbounded-wait` still
  reports zero unadjudicated findings (ratchet untouched).

## Risk budget

- Acceptable: memo memory growth bounded by distinct `(path, visited)`
  pairs per expansion call (strictly less work than the recomputation it
  replaces).
- Out of bounds: ratchet changes, resolver precedence-rule changes,
  cross-fn memo sharing, corpus behavior changes beyond the dedup fix.
