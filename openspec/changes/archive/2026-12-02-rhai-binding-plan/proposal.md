# Proposal: rhai-binding-plan

## Why

A rhai `script:` step pays the full inbound conversion of `properties`, `headers`,
and `body` on **every** evaluation, even for containers the script never
mentions. Measured on a persistent-exchange harness (one exchange,
`loop: { count: R }`, ms per evaluation, 5001 bound entries): a script that
never references `properties` costs **1.71 ms** on v0.71 where v0.56 cost
0.16 ms; touching one key raises it to 3.04 ms. Regression bd rc-nw8ly
(discovered-from rc-m01r9). `eval` and `import` are disabled at compile time
(`lib.rs` sandbox), so the rhai AST is a closed universe: an identifier the AST
never mentions cannot be read at runtime — except scope-presence queries
(`is_def_var`) and indirect `Fn`/`call` dispatch, which the plan's
AST-surface enumeration classifies explicitly. That makes the reachable
surface computable at create time.

## What Changes

- `camel-language-rhai` computes a **binding plan** once per mutating
  expression at create time, by walking the cached AST with a complete
  AST-surface enumeration table (every surface classified; unknown → `Full`).
  The binding decision is computed from exactly three inputs (AMENDMENT 4):
  (a) `Expr::Variable` nodes carrying a container name — a chain whose
  first link is a literal key READ with no assignment, method call, call
  argument, or for-in source rooted at it keeps `Pruned` (read-only by
  construction: writes force `Full` because rhai re-checks aggregate
  container size on map writes); every other Variable use is `Full`;
  (b) binders of the name (`let`/`const`, for variable and counter,
  function parameter, closure parameter or capture) force `Full`;
  (c) ANY `is_def_var` call forces `Full` for all three containers (its
  argument can be computed). READER CALLS ARE NOT BINDING INPUTS: the
  script-step readers read the pre-run state through a per-container
  conversion view (materialised bind values first, pre-run JSON maps for
  keys the bind did not materialise, retained for the evaluation), so any
  invocation — literal, aliased, computed, or reached through rhai's
  string→`FnPtr` coercion — returns the pre-run value regardless of the
  plan, and a reader-only script keeps its container on `Skip`. Plus a
  `may_mutate` flag per container (conservative `true` in phase 1; phase 2
  sets it `false` only when the read-only proof is closed; pre-authorized
  fallback drops that behavior).
- The mutating path (`eval_mut_sync` and its caller) applies the plan to
  inbound conversion, scope binding, and the write-back diff: skipped
  containers are not converted, not bound, and not diffed; pruned containers
  convert, bind, and diff only their literal keys; `Full` behaves as today.
  Caller-side exchange field snapshots are unchanged.
- `property()`, `header()`, `has_property()`, `has_header()` on the mutating
  path read the **pre-run state** through one conversion view per container
  as described above — so a reader call no longer forces a full bind and
  every value converts at most once per evaluation. Semantics preserved
  exactly: absent and stored `null` both read as unit, `has_*` tests key
  containment, readers see the pre-run snapshot.
- Read-only expressions, predicates, and predicate groups keep their current
  path (recorded as a follow-up, not done here).
- Docs (`docs/src/languages/rhai.md`) cost model rewritten: cost proportional
  to what the script can reach; published table replaced with the
  persistent-harness numbers. Spec delta in `language-value-boundary`.

Explicitly excluded: no port of the lean transaction (mission 667, refuted at
1.09x), no `camel-api` change, no new dependency, no proxy `Dynamic` type, no
COW/mutation counter on `Exchange`, no wall-time assertions in unit tests,
no pruning of written containers via `set_max_map_size` compensation
(bd rc-7md01, needs a rhai counting-rules probe first).

## Acceptance criteria

- Harness classes (medians of 3, per evaluation): A — 5001-key map present,
  never referenced: ≤0.05 ms (≥30x vs 1.71). B — script step whose script
  reads one key and writes nothing (read-only SPI surface unchanged): ≤1.90 ms
  (vs 3.06). C — wide map (5001 separate properties), read-only touch of two
  keys: ≤0.06 ms (vs 3.52). C' — wide map, two keys WRITTEN: `Full` by
  design, no target, measured and recorded. D — no regression, one key
  read+written: ≤3.40 ms (vs 3.31).
- All eleven prescribed unit tests green; existing suite stays green.
- Every existing `language-value-boundary` scenario stays true.

## Risk budget

The plan is conservative by construction: `Full` on any unrecognised AST shape
costs time, never correctness. The accepted risk is a wrong `Skip`/`Pruned`
breaking a user script; mitigated by the closed-universe argument, the
equivalence-oracle test, and the reviewer refusals. Behavioural risk is
bounded to the mutating path.

Affected crates: `camel-language-rhai` (+ its docs and the spec delta).
bd: rc-nw8ly.
