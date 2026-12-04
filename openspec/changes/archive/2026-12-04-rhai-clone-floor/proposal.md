# Proposal: rhai-clone-floor

## Why

The binding plan (bd rc-nw8ly, landed `26224f785`) bounded conversion, binding,
and diff to script reachability, but `RhaiMutatingExpression::evaluate`
(`camel-language-rhai/src/lib.rs:1622`) still deep-clones `input.headers`,
`properties`, and `input.body` BEFORE the plan is consulted. At 5001 bound
entries that clone costs ~0.15 ms per evaluation, superlinear (~17x at 5x
entries), and it is paid even when the plan says `Skip` — the whole win the
plan computes is given back on the handoff. Persistent-exchange harness,
ms per evaluation (medians of 3, mission 668 follow-up bd rc-q0iq7):

| class | today | target |
|---|---|---|
| A. map present, script never references it | 0.162 | <=0.05 |
| B. read-only touch, one key | 1.172 | <=1.90 (no regress) |
| C. wide map, read-only | 0.150 | <=0.06 |
| D. one-key read+write | 1.93 | <=2.0 (no regress) |

"Clone only what the plan binds" is not an option: reader reachability is not a
binding input (archived binding-plan design, AMENDMENT 4) — any script can
reach `property()`/`header()` through rhai's string-to-`FnPtr` coercion, so
readers must always hold the full pre-run map. Cloning less therefore means
not cloning at all: ownership.

## What Changes

- Port ONLY the ownership guard from the parked, reviewed mission-667 branch
  (`feature/rhai-lean-transaction`): `MutatingEvalGuard` (`mem::take` into
  `Arc`s, restore on every NON-LEAKED exit path — a leaked in-flight future
  is the owner-accepted caveat and skips restore — with a counted fallback
  clone only while the worker still holds a handle), `unwrap_or_clone_arc`,
  the test-only
  `TestGate` scaffolding, and its restore tests. NOT the lean transaction,
  comparator, path deltas, write-back, or scope binding — superseded by the
  binding plan.
- Change the worker protocol: `eval_mut_sync` takes the containers as borrows
  of the guard's `Arc`s and returns only the validated result (value, entry
  deltas, body change); the async side recovers ownership (`Arc::try_unwrap`)
  and commits. This avoids the worker-side recovery deep clone that a
  whole-map return would force while the dispatch closure still holds its
  handle.
- `GUARD_FALLBACK_CLONES` (test-only counter in `transaction.rs`) becomes
  live semantics: zero on the success path, exactly the fallback events on
  the timeout/drop paths.
- Excluded: `camel-api`, other crates, new dependencies, proxy `Dynamic`,
  COW/mutation counters on `Exchange`, docs number inventions.
- Documented deviation (owner-accepted amendment 2): the execution-timeout
  deadline covers worker eval + validation; delta application moves to the
  async side (synchronous, unpreemptible after the join resolves). Behaviour
  is identical except for the documented µs-scale application window after
  validation; timeout class, detail message, restore, and no-partial-commit
  are unchanged. Two further accepted caveats: a leaked in-flight future
  (mem::forget/Box::leak/ManuallyDrop/leaked task) leaves the exchange with
  Default placeholders — a regression for the leak escape hatch vs today's
  clone-upfront, stated on the rustdoc — while alive the placeholders are
  unobservable through the `&mut` borrow; destructor-panic ordering applies
  to every `Body` variant. Performance targets are NOT waived by the
  blessing: a miss parks the mission.

## Acceptance criteria

- The prescribed tests pass: handoff no-clone, drop-restore, timeout-restore,
  eval-error-restore, worker-panic-restore, skipped-container no-clone with
  reader reachability, and no partial transaction on a late outbound refusal
  — with exact counter pins (0 on success/skip/error/panic; exactly 3 on
  gated timeout/drop) and no wall-time assertions.
- Every existing `camel-language-rhai` test stays green (347-count suite,
  binding-plan plan tests and oracle included).
- The four harness classes meet their targets above (medians of 3,
  persistent-exchange harness `measure4.py`/`shapes.py`).
- All quality gates exit 0.

## Risk budget

- Exit-path restore correctness is the risk: mitigated by porting the
  667-reviewed guard shape verbatim and by the prescribed restore tests
  (gated worker, no wall-time assertions).
- Protocol change touches five test call sites; mitigated by a test-side
  commit-equivalent helper so existing assertions stand unchanged.
- Below-target results on ANY of the four acceptance classes (A, B, C, D)
  are parked with numbers and diagnosis, not redesigned — the blessing does
  not waive the targets.

Bd: rc-q0iq7 (p2, discovered-from rc-nw8ly).
